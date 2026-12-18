//! Field binding and expression evaluation.
use crate::agg;
use crate::expr::{parse_expr, Expr, Op};
use crate::funcs;
use crate::state::*;
use crate::value::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

/// Evaluation context of a LOAD statement (or of a standalone expression).
pub struct Ctx<'a> {
    pub st: &'a State,
    /// The lower LOADs of a chain do not feed the table: RowNo() is 0 there
    pub top: bool,
    pub rows: &'a [Row],
    pub cur: Cell<usize>,
    pub iter: Cell<usize>,
    /// Input records kept by WHERE (for Previous)
    pub kept: RefCell<Vec<usize>>,
    pub prev_depth: Cell<usize>,
    pub out_fields: Vec<String>,
    pub out: RefCell<Vec<Row>>,
    pub row_base: usize,
    pub sub: RefCell<HashMap<usize, Value>>,
    pub exists: RefCell<HashMap<String, HashSet<Key>>>,
    pub group: RefCell<Option<std::rc::Rc<Vec<usize>>>>,
}

impl<'a> Ctx<'a> {
    pub fn new(st: &'a State, rows: &'a [Row], in_load: bool) -> Self {
        Ctx {
            st,
            top: in_load,
            rows,
            cur: Cell::new(0),
            iter: Cell::new(1),
            kept: RefCell::new(vec![]),
            prev_depth: Cell::new(0),
            out_fields: vec![],
            out: RefCell::new(vec![]),
            row_base: 0,
            sub: RefCell::new(HashMap::new()),
            exists: RefCell::new(HashMap::new()),
            group: RefCell::new(None),
        }
    }
}

/// Functions whose first argument refers to a field by name.
fn field_name_arg(f: &str) -> &'static [usize] {
    match f {
        "exists" | "peek" | "fieldvalue" | "fieldindex" | "fieldvaluecount" => &[0],
        "lookup" => &[0, 1],
        _ => &[],
    }
}

/// Replaces field names with columns or, failing that, with the value of a variable.
pub fn bind(e: &Expr, fields: &HashMap<String, usize>, st: &State, in_load: bool) -> R<Expr> {
    Ok(match e {
        Expr::Lit(_) | Expr::Col(_) => e.clone(),
        Expr::Field(n, quoted) => {
            if let Some(i) = fields.get(n) {
                return Ok(Expr::Col(*i));
            }
            if let Some(k) = n.strip_prefix('@').and_then(|k| k.parse::<usize>().ok()) {
                if k >= 1 && k <= fields.len() {
                    return Ok(Expr::Col(k - 1));
                }
            }
            if let Some(v) = st.var(n) {
                return Ok(Expr::Lit(v.clone()));
            }
            if !in_load {
                return Ok(Expr::Lit(Value::Null));
            }
            let mut hint = match fields.keys().find(|f| f.eq_ignore_ascii_case(n)) {
                Some(f) => format!(" (names are case-sensitive: “{f}” exists)"),
                None => {
                    let mut l: Vec<_> = fields.iter().collect();
                    l.sort_by_key(|x| x.1);
                    let l: Vec<&str> = l.iter().take(12).map(|x| x.0.as_str()).collect();
                    format!(". Available fields: {}", if l.is_empty() { "none".into() } else { l.join(", ") })
                }
            };
            if *quoted && hint.is_empty() {
                hint = String::new();
            }
            return err(E_FIELD, format!("Field not found: “{n}”{hint}"));
        }
        Expr::Un(o, a) => Expr::Un(*o, Box::new(bind(a, fields, st, in_load)?)),
        Expr::Bin(o, a, b) => {
            Expr::Bin(*o, Box::new(bind(a, fields, st, in_load)?), Box::new(bind(b, fields, st, in_load)?))
        }
        Expr::Call { name, args, distinct, id } => {
            if !funcs::known(name) {
                return err(E_SEMANTIC, format!("Unknown or unsupported function: {name}()"));
            }
            let names = field_name_arg(name);
            let mut v = Vec::with_capacity(args.len());
            for (i, a) in args.iter().enumerate() {
                if names.contains(&i) {
                    if let Expr::Field(n, _) = a {
                        v.push(Expr::Lit(Value::str(n)));
                        continue;
                    }
                }
                v.push(bind(a, fields, st, in_load)?);
            }
            if name == "exists" && args.len() == 1 {
                let n = match &v[0] {
                    Expr::Lit(x) => x.text(),
                    _ => return err(E_SEMANTIC, "Exists() expects a field name"),
                };
                v.push(bind(&Expr::Field(n, true), fields, st, in_load)?);
            }
            Expr::Call { name: name.clone(), args: v, distinct: *distinct, id: *id }
        }
    })
}

pub fn eval_text(st: &State, s: &str) -> R<Value> {
    let e = bind(&parse_expr(s)?, &HashMap::new(), st, false)?;
    eval(&e, &Ctx::new(st, &[], false))
}

pub fn eval(e: &Expr, c: &Ctx) -> R<Value> {
    Ok(match e {
        Expr::Lit(v) => v.clone(),
        Expr::Col(i) => c.rows.get(c.cur.get()).map_or(Value::Null, |r| r[*i].clone()),
        Expr::Field(n, _) => return err(E_FIELD, format!("Field not found: “{n}”")),
        Expr::Un(op, a) => {
            let v = eval(a, c)?;
            let env = &c.st.env;
            match op {
                Op::Not => {
                    if v.is_null() {
                        Value::Null
                    } else {
                        Value::bool(!env.truth(&v))
                    }
                }
                Op::Neg => env.num(&v).map_or(Value::Null, |n| Value::num(-n)),
                Op::BitNot => env.num(&v).map_or(Value::Null, |n| Value::num(!(n as i64) as f64)),
                _ => env.num(&v).map_or(Value::Null, Value::num),
            }
        }
        Expr::Bin(op, a, b) => {
            let env = &c.st.env;
            match op {
                Op::And => return Ok(Value::bool(env.truth(&eval(a, c)?) && env.truth(&eval(b, c)?))),
                Op::Or => return Ok(Value::bool(env.truth(&eval(a, c)?) || env.truth(&eval(b, c)?))),
                _ => {}
            }
            binary(*op, &eval(a, c)?, &eval(b, c)?, c)
        }
        Expr::Call { name, args, distinct, id } => {
            if agg::is_agg(name) {
                return agg_call(name, args, *distinct, c);
            }
            funcs::call(name, args, *id, c)?
        }
    })
}

fn binary(op: Op, a: &Value, b: &Value, c: &Ctx) -> Value {
    let env = &c.st.env;
    let arith = |f: fn(f64, f64) -> f64| match (env.num(a), env.num(b)) {
        (Some(x), Some(y)) => Value::num(f(x, y)),
        _ => Value::Null,
    };
    let bits = |f: fn(i32, i32) -> i32| match (env.num(a), env.num(b)) {
        (Some(x), Some(y)) => Value::num(f(x as i64 as i32, y as i64 as i32) as f64),
        _ => Value::Null,
    };
    let rel = |f: fn(std::cmp::Ordering) -> bool| {
        if a.is_null() || b.is_null() {
            return Value::bool(false);
        }
        Value::bool(f(compare(a, b, c)))
    };
    match op {
        Op::Add => arith(|x, y| x + y),
        Op::Sub => arith(|x, y| x - y),
        Op::Mul => arith(|x, y| x * y),
        Op::Div => arith(|x, y| x / y),
        Op::Cat => Value::str(a.text() + &b.text()),
        Op::BitAnd => bits(|x, y| x & y),
        Op::BitOr => bits(|x, y| x | y),
        Op::BitXor => bits(|x, y| x ^ y),
        Op::Shl => bits(|x, y| x.wrapping_shl(y as u32)),
        Op::Shr => bits(|x, y| x.wrapping_shr(y as u32)),
        Op::Eq => rel(|o| o.is_eq()),
        Op::Ne => rel(|o| o.is_ne()),
        Op::Lt => rel(|o| o.is_lt()),
        Op::Le => rel(|o| o.is_le()),
        Op::Gt => rel(|o| o.is_gt()),
        Op::Ge => rel(|o| o.is_ge()),
        Op::Precedes => Value::bool(!a.is_null() && !b.is_null() && a.text() < b.text()),
        Op::Follows => Value::bool(!a.is_null() && !b.is_null() && a.text() > b.text()),
        Op::Like => Value::bool(!a.is_null() && !b.is_null() && wild(&a.text(), &b.text())),
        Op::Xor => Value::bool(env.truth(a) != env.truth(b)),
        _ => Value::Null,
    }
}

/// Numeric comparison if both operands allow it, otherwise textual.
pub fn compare(a: &Value, b: &Value, c: &Ctx) -> std::cmp::Ordering {
    let env = &c.st.env;
    if let (Some(x), Some(y)) = (env.num(a), env.num(b)) {
        return x.partial_cmp(&y).unwrap_or(std::cmp::Ordering::Equal);
    }
    a.text().cmp(&b.text())
}

/// Pattern with * and ?, case-insensitive.
pub fn wild(s: &str, p: &str) -> bool {
    let s: Vec<char> = s.to_lowercase().chars().collect();
    let p: Vec<char> = p.to_lowercase().chars().collect();
    let (mut i, mut j, mut star, mut mark) = (0, 0, usize::MAX, 0);
    while i < s.len() {
        if j < p.len() && p[j] == '*' {
            star = j;
            mark = i;
            j += 1;
        } else if j < p.len() && (p[j] == '?' || p[j] == s[i]) {
            i += 1;
            j += 1;
        } else if star != usize::MAX {
            j = star + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    p[j..].iter().all(|c| *c == '*')
}

fn agg_call(name: &str, args: &[Expr], distinct: bool, c: &Ctx) -> R<Value> {
    let Some(g) = c.group.borrow().clone() else {
        return err(E_SEMANTIC, format!("{name}() is an aggregation: it is only allowed in an aggregated LOAD"));
    };
    let save = c.cur.get();
    let mut cols: Vec<Vec<Value>> = Vec::with_capacity(args.len());
    for a in args {
        let mut v = Vec::with_capacity(g.len());
        for i in g.iter() {
            c.cur.set(*i);
            v.push(eval(a, c)?);
        }
        if g.is_empty() && matches!(a, Expr::Lit(_)) {
            v.push(eval(a, c)?);
        }
        cols.push(v);
    }
    c.cur.set(save);
    if g.is_empty() {
        if let Some(f) = cols.first_mut() {
            f.clear();
        }
    }
    agg::aggregate(name, &cols, distinct, &c.st.env)
}
