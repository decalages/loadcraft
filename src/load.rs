//! Runs a LOAD: filtering, evaluation, aggregation, then transformation prefixes.
use crate::agg;
use crate::eval::{bind, eval, Ctx};
use crate::expr::Expr;
use crate::funcs::{field_values, split_field};
use crate::state::*;
use crate::stmt::{Item, Join, Load};
use crate::value::*;
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub struct Input {
    pub fields: Vec<String>,
    pub rows: Rc<Vec<Row>>,
}
pub struct Output {
    pub fields: Vec<String>,
    pub rows: Vec<Row>,
}

pub fn index_of(f: &[String]) -> HashMap<String, usize> {
    f.iter().enumerate().map(|(i, n)| (n.clone(), i)).collect()
}
pub fn row_key(r: &Row) -> Vec<Key> {
    r.iter().map(|v| v.key()).collect()
}
/// Qlik sort order: NULL, numbers, then texts.
pub fn sort_cmp(a: &Value, b: &Value) -> Ordering {
    match (a.raw_num(), b.raw_num()) {
        (Some(x), Some(y)) => x.total_cmp(&y),
        (Some(_), None) => if b.is_null() { Ordering::Greater } else { Ordering::Less },
        (None, Some(_)) => if a.is_null() { Ordering::Less } else { Ordering::Greater },
        _ => match (a.is_null(), b.is_null()) {
            (true, true) => Ordering::Equal,
            (true, _) => Ordering::Less,
            (_, true) => Ordering::Greater,
            _ => {
                let (x, y) = (a.text(), b.text());
                x.to_lowercase().cmp(&y.to_lowercase()).then_with(|| x.cmp(&y))
            }
        },
    }
}

/// Names of the fields produced by a LOAD list.
pub fn output_fields(l: &Load, input: &[String]) -> R<Vec<String>> {
    let mut v: Vec<String> = vec![];
    for i in &l.items {
        match i {
            Item::Star => v.extend(input.iter().cloned()),
            Item::Field { name, .. } => v.push(name.clone()),
        }
    }
    let mut s = HashSet::new();
    for n in &v {
        if !s.insert(n) {
            return err(E_SEMANTIC, format!("Field names must be unique within a table: “{n}” appears twice"));
        }
    }
    Ok(v)
}

fn has_agg(e: &Expr) -> bool {
    let mut r = false;
    e.walk(&mut |x| r |= matches!(x, Expr::Call { name, .. } if agg::is_agg(name)));
    r
}

/// Checks that a non-aggregated field is listed in GROUP BY.
fn check_group(e: &Expr, group: &[Expr], input: &[String]) -> R<()> {
    if group.contains(e) {
        return Ok(());
    }
    match e {
        Expr::Col(i) => err(
            E_SEMANTIC,
            format!("Invalid expression: “{}” must be aggregated or listed in GROUP BY", input.get(*i).map_or("", |s| s)),
        ),
        Expr::Call { name, args, .. } if !agg::is_agg(name) => args.iter().try_for_each(|a| check_group(a, group, input)),
        Expr::Un(_, a) => check_group(a, group, input),
        Expr::Bin(_, a, b) => check_group(a, group, input).and_then(|_| check_group(b, group, input)),
        _ => Ok(()),
    }
}

pub struct RunOpts {
    /// Last level: its values feed Exists()
    pub top: bool,
    pub row_base: usize,
    pub first: Option<usize>,
}

pub fn run(st: &State, l: &Load, input: &Input, o: &RunOpts) -> R<Output> {
    let fields = output_fields(l, &input.fields)?;
    let ix = index_of(&input.fields);
    let b = |e: &Expr| bind(e, &ix, st, true);
    let mut exprs: Vec<Expr> = vec![];
    for i in &l.items {
        match i {
            Item::Star => exprs.extend((0..input.fields.len()).map(Expr::Col)),
            Item::Field { e, .. } => exprs.push(b(e)?),
        }
    }
    let filter = l.filter.as_ref().map(b).transpose()?;
    let while_ = l.while_.as_ref().map(b).transpose()?;
    let group: Vec<Expr> = l.group.iter().map(b).collect::<R<_>>()?;
    let aggregated = !group.is_empty() || exprs.iter().any(has_agg);

    let sorted;
    let rows: &[Row] = if l.order.is_empty() {
        &input.rows
    } else {
        let mut keys = vec![];
        for (e, desc) in &l.order {
            let k = match e {
                Expr::Lit(Value::Num(n)) if *n >= 1.0 && *n as usize <= input.fields.len() => Expr::Col(*n as usize - 1),
                _ => b(e)?,
            };
            keys.push((k, *desc));
        }
        let c = Ctx::new(st, &input.rows, true);
        let mut dec: Vec<(Vec<Value>, usize)> = Vec::with_capacity(input.rows.len());
        for i in 0..input.rows.len() {
            c.cur.set(i);
            dec.push((keys.iter().map(|k| eval(&k.0, &c)).collect::<R<_>>()?, i));
        }
        dec.sort_by(|a, b| {
            keys.iter()
                .enumerate()
                .map(|(k, (_, d))| {
                    let o = sort_cmp(&a.0[k], &b.0[k]);
                    if *d { o.reverse() } else { o }
                })
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal)
        });
        sorted = dec.into_iter().map(|(_, i)| input.rows[i].clone()).collect::<Vec<_>>();
        &sorted
    };

    let mut c = Ctx::new(st, rows, true);
    c.out_fields = fields.clone();
    c.row_base = o.row_base;
    c.top = o.top;

    // Sets of values looked up by Exists()
    let mut names: HashSet<String> = HashSet::new();
    for e in exprs.iter().chain(&filter).chain(&while_) {
        e.walk(&mut |x| {
            if let Expr::Call { name, args, .. } = x {
                if let ("exists", Some(Expr::Lit(v))) = (name.as_str(), args.first()) {
                    names.insert(v.text());
                }
            }
        });
    }
    let sets = names.into_iter().map(|n| {
        let s: HashSet<Key> = field_values(st, &n).iter().map(|v| v.key()).collect();
        (n, s)
    });
    c.exists = RefCell::new(sets.collect());
    let track: Vec<(String, usize)> = if o.top {
        c.exists.borrow().keys().filter_map(|n| Some((n.clone(), fields.iter().position(|f| f == n)?))).collect()
    } else {
        vec![]
    };

    // SubField(text, delimiter) without a number: one row per fragment
    let mut gens: Vec<(usize, Expr, Expr)> = vec![];
    for e in &exprs {
        e.walk(&mut |x| {
            if let Expr::Call { name, args, id, .. } = x {
                if name == "subfield" && args.len() == 2 {
                    gens.push((*id, args[0].clone(), args[1].clone()));
                }
            }
        });
    }

    let mut seen: HashSet<Vec<Key>> = HashSet::new();
    let limit = o.first.unwrap_or(usize::MAX);
    let mut push = |c: &Ctx, r: Row| -> bool {
        if l.distinct && !seen.insert(row_key(&r)) {
            return c.out.borrow().len() < limit;
        }
        for (n, i) in &track {
            if !r[*i].is_null() {
                if let Some(s) = c.exists.borrow_mut().get_mut(n) {
                    s.insert(r[*i].key());
                }
            }
        }
        c.out.borrow_mut().push(r);
        let full = c.out.borrow().len() >= limit;
        !full
    };

    let mut groups: Vec<Vec<usize>> = vec![];
    let mut gmap: HashMap<Vec<Key>, usize> = HashMap::new();
    'rows: for i in 0..rows.len() {
        if limit == 0 {
            break;
        }
        if i % 4096 == 0 {
            st.check_cancel()?;
        }
        c.cur.set(i);
        c.iter.set(1);
        let mut kept = false;
        loop {
            if let Some(w) = &while_ {
                if !st.env.truth(&eval(w, &c)?) {
                    break;
                }
                if c.iter.get() % 4096 == 0 {
                    st.check_cancel()?;
                }
                if c.iter.get() > 50_000_000 {
                    return err(E_GENERAL, "Endless WHILE loop in a LOAD");
                }
            }
            let ok = match &filter {
                Some(f) => st.env.truth(&eval(f, &c)?),
                None => true,
            };
            if ok {
                kept = true;
                if aggregated {
                    let k: Vec<Key> = group.iter().map(|g| eval(g, &c).map(|v| v.key())).collect::<R<_>>()?;
                    let n = groups.len();
                    let g = *gmap.entry(k).or_insert(n);
                    if g == n {
                        groups.push(vec![]);
                    }
                    groups[g].push(i);
                } else if gens.is_empty() {
                    let r: Row = exprs.iter().map(|e| eval(e, &c)).collect::<R<_>>()?;
                    if !push(&c, r) {
                        break 'rows;
                    }
                } else {
                    let mut parts: Vec<Vec<Value>> = vec![];
                    for (_, t, d) in &gens {
                        let t = eval(t, &c)?;
                        parts.push(if t.is_null() {
                            vec![Value::Null]
                        } else {
                            split_field(&t.text(), &eval(d, &c)?.text()).iter().map(|s| st.env.interpret(s)).collect()
                        });
                    }
                    let total: usize = parts.iter().map(|p| p.len()).product();
                    for mut k in 0..total {
                        for (g, p) in gens.iter().zip(&parts).rev() {
                            c.sub.borrow_mut().insert(g.0, p[k % p.len()].clone());
                            k /= p.len();
                        }
                        let r: Row = exprs.iter().map(|e| eval(e, &c)).collect::<R<_>>()?;
                        if !push(&c, r) {
                            break 'rows;
                        }
                    }
                }
            }
            if while_.is_none() {
                break;
            }
            c.iter.set(c.iter.get() + 1);
        }
        if kept {
            c.kept.borrow_mut().push(i);
        }
    }
    if aggregated {
        exprs.iter().try_for_each(|e| check_group(e, &group, &input.fields))?;
        if group.is_empty() && groups.is_empty() {
            groups.push(vec![]);
        }
        for g in groups {
            c.cur.set(g.first().copied().unwrap_or(0));
            *c.group.borrow_mut() = Some(Rc::new(g));
            let r: Row = exprs.iter().map(|e| eval(e, &c)).collect::<R<_>>()?;
            if !push(&c, r) {
                break;
            }
        }
    }
    let rows = c.out.into_inner();
    Ok(Output { fields, rows })
}

pub fn crosstable(d: Output, attr: &str, data: &str, n: usize) -> Output {
    let n = n.min(d.fields.len());
    let mut fields = d.fields[..n].to_vec();
    fields.extend([attr.to_string(), data.to_string()]);
    let mut rows = vec![];
    for r in d.rows {
        for (i, v) in r.iter().enumerate().skip(n).filter(|x| !x.1.is_null()) {
            let mut o = r[..n].to_vec();
            o.push(Value::str(&d.fields[i]));
            o.push(v.clone());
            rows.push(o);
        }
    }
    Output { fields, rows }
}

/// One table per attribute: (suffix, table)
pub fn generic(d: Output) -> R<Vec<(String, Output)>> {
    let n = d.fields.len();
    if n < 3 {
        return err(E_SEMANTIC, "GENERIC expects at least three fields");
    }
    let mut out: Vec<(String, Output)> = vec![];
    for r in d.rows {
        let a = r[n - 2].text();
        let i = match out.iter().position(|x| x.0 == a) {
            Some(i) => i,
            None => {
                let mut f = d.fields[..n - 2].to_vec();
                f.push(a.clone());
                out.push((a, Output { fields: f, rows: vec![] }));
                out.len() - 1
            }
        };
        let mut o = r[..n - 2].to_vec();
        o.push(r[n - 1].clone());
        out[i].1.rows.push(o);
    }
    Ok(out)
}

fn need(f: &[String], n: &str) -> R<usize> {
    f.iter().position(|x| x == n).ok_or_else(|| QErr { code: E_FIELD, msg: format!("Field not found: “{n}”") })
}

/// Walks the root -> node paths; `visit` receives the row indices of the path.
fn walk_tree(d: &Output, id: usize, parent: usize, visit: &mut dyn FnMut(&[usize])) {
    let ids: HashSet<Key> = d.rows.iter().map(|r| r[id].key()).collect();
    let mut kids: HashMap<Key, Vec<usize>> = HashMap::new();
    let mut roots = vec![];
    for (i, r) in d.rows.iter().enumerate() {
        let k = r[parent].key();
        if k == Key::Null || !ids.contains(&k) {
            roots.push(i)
        } else {
            kids.entry(k).or_default().push(i)
        }
    }
    let mut stack: Vec<Vec<usize>> = roots.into_iter().rev().map(|i| vec![i]).collect();
    while let Some(p) = stack.pop() {
        visit(&p);
        if let Some(k) = kids.get(&d.rows[*p.last().unwrap()][id].key()) {
            for i in k.iter().rev().filter(|i| !p.contains(i)) {
                let mut q = p.clone();
                q.push(*i);
                stack.push(q);
            }
        }
    }
}

pub fn hierarchy(d: Output, a: &[String]) -> R<Output> {
    if a.len() < 3 {
        return err(E_SYNTAX, "HIERARCHY expects at least NodeID, ParentID, NodeName");
    }
    let (id, pa, nm) = (need(&d.fields, &a[0])?, need(&d.fields, &a[1])?, need(&d.fields, &a[2])?);
    let opt = |i: usize| a.get(i).filter(|s| !s.is_empty());
    let src = opt(4).map_or(Ok(nm), |s| need(&d.fields, s))?;
    let delim = opt(6).map_or("/", |s| s);
    let mut paths = vec![];
    walk_tree(&d, id, pa, &mut |p| paths.push(p.to_vec()));
    let depth = paths.iter().map(|p| p.len()).max().unwrap_or(0);
    let mut fields = d.fields.clone();
    fields.extend((1..=depth).map(|i| format!("{}{i}", a[2])));
    fields.extend([opt(3), opt(5), opt(7)].into_iter().flatten().cloned());
    let rows = paths
        .iter()
        .map(|p| {
            let mut r = d.rows[*p.last().unwrap()].clone();
            r.extend((0..depth).map(|i| p.get(i).map_or(Value::Null, |k| d.rows[*k][nm].clone())));
            if opt(3).is_some() {
                r.push(if p.len() > 1 { d.rows[p[p.len() - 2]][nm].clone() } else { Value::Null });
            }
            if opt(5).is_some() {
                r.push(Value::str(p.iter().map(|k| d.rows[*k][src].text()).collect::<Vec<_>>().join(delim)));
            }
            if opt(7).is_some() {
                r.push(Value::num(p.len() as f64));
            }
            r
        })
        .collect();
    Ok(Output { fields, rows })
}

pub fn hierarchy_belongs(d: Output, a: &[String]) -> R<Output> {
    if a.len() < 5 {
        return err(E_SYNTAX, "HIERARCHYBELONGSTO expects NodeID, ParentID, NodeName, AncestorID, AncestorName");
    }
    let (id, pa, nm) = (need(&d.fields, &a[0])?, need(&d.fields, &a[1])?, need(&d.fields, &a[2])?);
    let others: Vec<usize> = (0..d.fields.len()).filter(|i| ![id, pa, nm].contains(i)).collect();
    let mut fields = vec![a[0].clone(), a[3].clone(), a[2].clone(), a[4].clone()];
    let diff = a.get(5).filter(|s| !s.is_empty());
    fields.extend(diff.cloned());
    fields.extend(others.iter().map(|i| d.fields[*i].clone()));
    let mut rows = vec![];
    walk_tree(&d, id, pa, &mut |p| {
        let me = &d.rows[*p.last().unwrap()];
        for (k, i) in p.iter().rev().enumerate() {
            let an = &d.rows[*i];
            let mut r = vec![me[id].clone(), an[id].clone(), me[nm].clone(), an[nm].clone()];
            if diff.is_some() {
                r.push(Value::num(k as f64));
            }
            r.extend(others.iter().map(|o| me[*o].clone()));
            rows.push(r);
        }
    });
    Ok(Output { fields, rows })
}

pub fn interval_match(st: &State, d: Output, a: &[String]) -> R<Output> {
    if a.is_empty() || d.fields.len() < 2 + a.len() - 1 {
        return err(E_SEMANTIC, "INTERVALMATCH expects a LOAD of: start, end, then the key fields");
    }
    let mut points: HashMap<Vec<Key>, Vec<(f64, Value)>> = HashMap::new();
    let mut seen = HashSet::new();
    let mut found = false;
    for t in &st.tables {
        let Some(c) = a.iter().map(|f| t.col(f)).collect::<Option<Vec<_>>>() else { continue };
        found = true;
        for r in t.rows.iter() {
            let ks: Vec<Key> = c.iter().map(|i| r[*i].key()).collect();
            if let Some(n) = st.env.num(&r[c[0]]) {
                if seen.insert(ks.clone()) {
                    points.entry(ks[1..].to_vec()).or_default().push((n, r[c[0]].clone()));
                }
            }
        }
    }
    if !found {
        return err(E_FIELD, format!("INTERVALMATCH: no loaded table contains {}", a.join(", ")));
    }
    points.values_mut().for_each(|p| p.sort_by(|x, y| x.0.total_cmp(&y.0)));
    let mut fields = vec![a[0].clone()];
    fields.extend(d.fields.iter().cloned());
    let mut rows = vec![];
    for r in d.rows {
        let (Some(lo), Some(hi)) = (st.env.num(&r[0]), st.env.num(&r[1])) else { continue };
        let k: Vec<Key> = r[2..2 + a.len() - 1].iter().map(|v| v.key()).collect();
        let Some(p) = points.get(&k) else { continue };
        for (_, v) in p[p.partition_point(|x| x.0 < lo)..].iter().take_while(|x| x.0 <= hi) {
            let mut o = vec![v.clone()];
            o.extend(r.iter().cloned());
            rows.push(o);
        }
    }
    Ok(Output { fields, rows })
}

fn common(a: &[String], b: &[String]) -> Vec<(usize, usize)> {
    a.iter().enumerate().filter_map(|(i, f)| Some((i, b.iter().position(|g| g == f)?))).collect()
}
fn join_key(r: &Row, c: impl Iterator<Item = usize>) -> Option<Vec<Key>> {
    let k: Vec<Key> = c.map(|i| r[i].key()).collect();
    (!k.contains(&Key::Null)).then_some(k)
}

pub fn join(l: &Output2, r: &Output, kind: Join) -> Output {
    let c = common(l.0, &r.fields);
    let extra: Vec<usize> = (0..r.fields.len()).filter(|i| !c.iter().any(|x| x.1 == *i)).collect();
    let mut fields = l.0.to_vec();
    fields.extend(extra.iter().map(|i| r.fields[*i].clone()));
    let mut map: HashMap<Vec<Key>, Vec<usize>> = HashMap::new();
    for (i, x) in r.rows.iter().enumerate() {
        if let Some(k) = join_key(x, c.iter().map(|x| x.1)) {
            map.entry(k).or_default().push(i);
        }
    }
    let mut used = vec![false; r.rows.len()];
    let mut rows = vec![];
    for x in l.1.iter() {
        let hits = join_key(x, c.iter().map(|x| x.0)).and_then(|k| map.get(&k));
        match hits {
            Some(h) => {
                for i in h {
                    used[*i] = true;
                    let mut o = x.clone();
                    o.extend(extra.iter().map(|e| r.rows[*i][*e].clone()));
                    rows.push(o);
                }
            }
            None if matches!(kind, Join::Left | Join::Outer) => {
                let mut o = x.clone();
                o.resize(fields.len(), Value::Null);
                rows.push(o);
            }
            None => {}
        }
    }
    if matches!(kind, Join::Right | Join::Outer) {
        for (i, x) in r.rows.iter().enumerate().filter(|x| !used[x.0]) {
            let _ = i;
            let mut o = vec![Value::Null; l.0.len()];
            c.iter().for_each(|(a, b)| o[*a] = x[*b].clone());
            o.extend(extra.iter().map(|e| x[*e].clone()));
            rows.push(o);
        }
    }
    Output { fields, rows }
}
/// Borrowed left table: (fields, rows)
pub struct Output2<'a>(pub &'a [String], pub &'a [Row]);

/// KEEP: rows kept on each side (None = unchanged)
pub fn keep(l: &Output2, r: &Output, kind: Join) -> (Option<Vec<Row>>, Option<Vec<Row>>) {
    let c = common(l.0, &r.fields);
    if c.is_empty() {
        return (None, None);
    }
    let lk: HashSet<_> = l.1.iter().filter_map(|x| join_key(x, c.iter().map(|x| x.0))).collect();
    let rk: HashSet<_> = r.rows.iter().filter_map(|x| join_key(x, c.iter().map(|x| x.1))).collect();
    let left = || l.1.iter().filter(|x| join_key(x, c.iter().map(|x| x.0)).is_some_and(|k| rk.contains(&k))).cloned().collect();
    let right = || r.rows.iter().filter(|x| join_key(x, c.iter().map(|x| x.1)).is_some_and(|k| lk.contains(&k))).cloned().collect();
    match kind {
        Join::Inner => (Some(left()), Some(right())),
        Join::Left => (None, Some(right())),
        Join::Right => (Some(left()), None),
        Join::Outer => (None, None),
    }
}
