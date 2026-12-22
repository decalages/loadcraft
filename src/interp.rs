//! Script execution: control flow, $ expansion, statements.
use crate::db::Conn;
use crate::env::{NumEnv, DEFAULTS};
use crate::eval::{bind, eval, eval_text, wild, Ctx};
use crate::expr::{parse_expr, Expr, Parser, T};
use crate::files::{self, Opts, Spec};
use crate::funcs::field_values;
use crate::load::{self, Input, Output, Output2, RunOpts};
use crate::paths::Resolver;
use crate::script::{parse_script, Node, Raw};
use crate::state::*;
use crate::stmt::{self, Item, Join, Load, Prefix, Rename, Source, Stmt};
use crate::value::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::{atomic::AtomicBool, Arc};

#[derive(Debug, Clone, PartialEq)]
enum Flow {
    Next,
    Exit(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    Info,
    Warn,
    Error,
}
pub type Logger = Arc<dyn Fn(Level, &str) + Send + Sync>;

pub struct Config {
    pub log: Logger,
    pub cancel: Arc<AtomicBool>,
    pub resolver: Resolver,
    pub connections: Vec<(String, String)>,
    pub vars: Vec<(String, String)>,
    pub allow_execute: bool,
    pub script_path: std::path::PathBuf,
}

type SubDef = (Vec<String>, Rc<Vec<Node>>);
type Pending = (Option<String>, Vec<Prefix>, Vec<Load>);

pub struct Interp {
    pub st: State,
    cfg: Config,
    subs: HashMap<String, SubDef>,
    alias: HashMap<String, String>,
    /// Successive rules (pattern, active); the last match wins
    qualify: Vec<(String, bool)>,
    null_as: Vec<(String, bool)>,
    map_using: Vec<(String, Option<String>)>,
    pending: Option<Pending>,
    conn: Option<Conn>,
    access: bool,
    depth: usize,
    pub errors: usize,
    warned: HashSet<String>,
}

fn rule(r: &[(String, bool)], f: &str) -> bool {
    r.iter().rev().find(|(p, _)| p == f || wild(f, p) && p.contains(['*', '?'])).is_some_and(|x| x.1)
}
fn same_fields(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|x| b.contains(x))
}

impl Interp {
    pub fn new(cfg: Config) -> Interp {
        let mut vars = BTreeMap::new();
        for (k, v) in DEFAULTS {
            vars.insert(k.to_string(), Value::str(v));
        }
        for (k, v) in [("ErrorMode", 1.0), ("ScriptError", 0.0), ("ScriptErrorCount", 0.0)] {
            vars.insert(k.into(), Value::num(v));
        }
        vars.insert("ScriptErrorList".into(), Value::str(""));
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
        let mut st = State {
            cancel: cfg.cancel.clone(),
            tables: vec![],
            last_table: None,
            maps: HashMap::new(),
            vars,
            env: NumEnv::build(|_| None),
            autonum: Default::default(),
            rng: std::cell::Cell::new(seed),
            start: crate::date::now_local(),
            script_path: cfg.script_path.clone(),
            cur_file: None,
            connection: None,
            resolver: cfg.resolver.clone(),
        };
        for (k, v) in &cfg.vars {
            st.set_var(k, Value::str(v));
        }
        Interp {
            st,
            cfg,
            subs: HashMap::new(),
            alias: HashMap::new(),
            qualify: vec![],
            null_as: vec![],
            map_using: vec![],
            pending: None,
            conn: None,
            access: false,
            depth: 0,
            errors: 0,
            warned: HashSet::new(),
        }
    }

    fn log(&self, s: impl AsRef<str>) {
        (self.cfg.log)(Level::Info, s.as_ref());
    }
    fn warn(&mut self, s: String) {
        if self.warned.insert(s.clone()) {
            (self.cfg.log)(Level::Warn, &s);
        }
    }

    pub fn run(&mut self, text: &str) -> R<()> {
        let nodes = parse_script(text, true)?;
        self.block(&nodes)?;
        if self.pending.is_some() {
            return err(E_SYNTAX, "The last LOAD has no data source");
        }
        Ok(())
    }

    // ------------------------------------------------------------ Expansion

    /// Replaces $(...); `depth` bounds circular references.
    fn expand(&mut self, s: &str, depth: usize) -> R<String> {
        if !s.contains("$(") {
            return Ok(s.to_string());
        }
        if depth > 40 {
            return err(E_SYNTAX, "Circular $(...) expansion");
        }
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(p) = rest.find("$(") {
            out += &rest[..p];
            let body = &rest[p + 2..];
            let mut d = 1;
            let mut end = None;
            let quoted = body.trim_start().starts_with('=');
            let mut q: Option<char> = None;
            for (i, c) in body.char_indices() {
                match (q, c) {
                    (Some(x), _) if c == x => q = None,
                    (Some(_), _) => {}
                    (None, '\'' | '"') if quoted => q = Some(c),
                    (None, '(') => d += 1,
                    (None, ')') => {
                        d -= 1;
                        if d == 0 {
                            end = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let Some(e) = end else { return err(E_SYNTAX, "Missing closing parenthesis in $(...)") };
            let inner = self.expand(&body[..e], depth + 1)?;
            let r = self.expand_one(inner.trim(), depth)?;
            out += &r;
            rest = &body[e + 1..];
        }
        out += rest;
        Ok(out)
    }

    fn expand_one(&mut self, inner: &str, depth: usize) -> R<String> {
        if let Some(e) = inner.strip_prefix('=') {
            return Ok(eval_text(&self.st, e)?.text());
        }
        let low = inner.to_lowercase();
        for (k, must) in [("must_include", true), ("include", false)] {
            if let Some(r) = low.strip_prefix(k) {
                if r.trim_start().starts_with('=') {
                    let path = inner[inner.find('=').unwrap() + 1..].trim().trim_matches(['\'', '"']).to_string();
                    let path = path.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(&path).to_string();
                    let txt = self
                        .st
                        .resolver
                        .resolve(&path)
                        .and_then(|p| std::fs::read(&p).ctx(E_FILE, format!("File to include {}", p.display())));
                    return match txt {
                        Ok(b) => {
                            self.log(format!("  Including {path}"));
                            files::decode(&b, None)
                        }
                        // An access outside the allowed folder is never silently ignored.
                        Err(e) if must || e.msg.starts_with("Access denied") => Err(e),
                        Err(_) => {
                            self.warn(format!("Include ignored, file not found: {path}"));
                            Ok(String::new())
                        }
                    };
                }
            }
        }
        if let Some(n) = inner.strip_prefix('#') {
            let v = self.st.var(n.trim()).cloned().unwrap_or(Value::Null);
            return Ok(self.st.env.num(&v).map_or("0".into(), num_text));
        }
        let (name, args) = match inner.find('(') {
            Some(p) if self.st.var(inner).is_none() && inner.ends_with(')') => {
                (inner[..p].trim(), Some(split_args(&inner[p + 1..inner.len() - 1])))
            }
            _ => (inner, None),
        };
        let Some(v) = self.st.var(name) else {
            self.warn(format!("Undefined variable: $({name})"));
            return Ok(String::new());
        };
        let mut t = v.text();
        if let Some(a) = args {
            for i in (1..=9).rev() {
                t = t.replace(&format!("${i}"), a.get(i - 1).map_or("", |s| s.trim()));
            }
        }
        self.expand(&t, depth + 1)
    }

    // ------------------------------------------------------------ Control flow

    fn block(&mut self, nodes: &[Node]) -> R<Flow> {
        for n in nodes {
            let f = self.node(n)?;
            if f != Flow::Next {
                return Ok(f);
            }
        }
        Ok(Flow::Next)
    }

    fn cond(&mut self, r: &Raw) -> R<bool> {
        let t = self.expand(&r.text, 0).map_err(|e| at(e, r))?;
        let v = eval_text(&self.st, &t).map_err(|e| at(e, r))?;
        Ok(self.st.env.truth(&v))
    }

    /// `while cond` / `until cond`: should the loop run (again)?
    fn loop_cond(&mut self, r: &Raw) -> R<bool> {
        let t = r.text.trim();
        let (w, c) = t.split_at(t.find(|c: char| !c.is_alphabetic()).unwrap_or(t.len()));
        let c = self.cond(&Raw { text: c.into(), line: r.line })?;
        match w.to_lowercase().as_str() {
            "while" => Ok(c),
            "until" => Ok(!c),
            _ => err(E_SYNTAX, format!("Line {}: WHILE or UNTIL expected", r.line)),
        }
    }

    fn node(&mut self, n: &Node) -> R<Flow> {
        match n {
            Node::Stmt(r) => self.guard(r),
            Node::If(arms) => {
                for (c, b) in arms {
                    let hit = match c {
                        Some(c) => self.cond(c)?,
                        None => true,
                    };
                    if hit {
                        return self.block(b);
                    }
                }
                Ok(Flow::Next)
            }
            Node::Switch(v, arms) => {
                let t = self.expand(&v.text, 0)?;
                let v = eval_text(&self.st, &t).map_err(|e| at(e, v))?;
                for (c, b) in arms {
                    let hit = match c {
                        None => true,
                        Some(c) => {
                            let t = self.expand(&c.text, 0)?;
                            let l = exprs(&t).map_err(|e| at(e, c))?;
                            let cx = Ctx::new(&self.st, &[], false);
                            let mut h = false;
                            for e in l {
                                let x = eval(&bind(&e, &HashMap::new(), &self.st, false)?, &cx)?;
                                h |= crate::eval::compare(&v, &x, &cx).is_eq();
                            }
                            h
                        }
                    };
                    if hit {
                        return self.block(b);
                    }
                }
                Ok(Flow::Next)
            }
            Node::Do { pre, post, body } => {
                loop {
                    if let Some(c) = pre {
                        if !self.loop_cond(c)? {
                            break;
                        }
                    }
                    match self.block(body)? {
                        Flow::Next => {}
                        Flow::Exit(w) if w == "do" => break,
                        f => return Ok(f),
                    }
                    if let Some(c) = post {
                        if !self.loop_cond(c)? {
                            break;
                        }
                    }
                }
                Ok(Flow::Next)
            }
            Node::For(r, body) => {
                let t = self.expand(&r.text, 0)?;
                let (var, a, b, s) = (|| -> R<_> {
                    let mut p = Parser::new(&t);
                    let var = p.name()?;
                    p.expect_op("=")?;
                    let a = p.expr()?;
                    if !p.kw("to") {
                        return p.unexpected("TO expected");
                    }
                    let b = p.expr()?;
                    let s = if p.kw("step") { p.expr()? } else { Expr::Lit(Value::Num(1.0)) };
                    if !p.at_end() {
                        return p.unexpected("end of FOR expected");
                    }
                    let cx = Ctx::new(&self.st, &[], false);
                    let ev = |e: &Expr| -> R<f64> {
                        let v = eval(&bind(e, &HashMap::new(), &self.st, false)?, &cx)?;
                        self.st.env.num(&v).ok_or(QErr { code: E_SEMANTIC, msg: "Non-numeric FOR loop bound".into() })
                    };
                    Ok((var, ev(&a)?, ev(&b)?, ev(&s)?))
                })()
                .map_err(|e| at(e, r))?;
                if s == 0.0 {
                    return Err(at(QErr { code: E_SEMANTIC, msg: "STEP 0 in a FOR loop".into() }, r));
                }
                let mut i = a;
                loop {
                    self.st.set_var(&var, Value::num(i));
                    if if s > 0.0 { i > b } else { i < b } {
                        break;
                    }
                    match self.block(body)? {
                        Flow::Next => {}
                        Flow::Exit(w) if w == "for" => break,
                        f => return Ok(f),
                    }
                    i = tidy(self.st.var(&var).and_then(|v| self.st.env.num(v)).unwrap_or(i) + s);
                }
                Ok(Flow::Next)
            }
            Node::ForEach(r, body) => {
                let t = self.expand(&r.text, 0)?;
                let (var, vals) = self.each_list(&t).map_err(|e| at(e, r))?;
                for v in vals {
                    self.st.set_var(&var, v);
                    match self.block(body)? {
                        Flow::Next => {}
                        Flow::Exit(w) if w == "for" => break,
                        f => return Ok(f),
                    }
                }
                Ok(Flow::Next)
            }
            Node::Sub(r, body) => {
                let mut p = Parser::new(&r.text);
                let name = p.name().map_err(|e| at(e, r))?;
                let mut params = vec![];
                if p.op("(") {
                    while !p.op(")") {
                        params.push(p.name().map_err(|e| at(e, r))?);
                        p.op(",");
                    }
                }
                self.subs.insert(name.to_lowercase(), (params, Rc::new(body.clone())));
                Ok(Flow::Next)
            }
            Node::Call(r) => self.call(r),
            Node::Exit(what, r) => {
                let t = r.text.trim();
                if !t.is_empty() {
                    let (w, c) = t.split_at(t.find(|c: char| !c.is_alphabetic()).unwrap_or(t.len()));
                    let c = self.cond(&Raw { text: c.into(), line: r.line })?;
                    let go = match w.to_lowercase().as_str() {
                        "when" => c,
                        "unless" => !c,
                        _ => return err(E_SYNTAX, format!("Line {}: WHEN or UNLESS expected", r.line)),
                    };
                    if !go {
                        return Ok(Flow::Next);
                    }
                }
                Ok(Flow::Exit(what.clone()))
            }
        }
    }

    fn each_list(&self, t: &str) -> R<(String, Vec<Value>)> {
        let mut p = Parser::new(t);
        let var = p.name()?;
        if !p.kw("in") {
            return p.unexpected("IN expected");
        }
        let cx = Ctx::new(&self.st, &[], false);
        let ev = |e: &Expr| eval(&bind(e, &HashMap::new(), &self.st, false)?, &cx);
        let mut vals = vec![];
        loop {
            let fun = match p.peek() {
                T::Id(s, false) => s.to_lowercase(),
                _ => String::new(),
            };
            if ["filelist", "dirlist", "fieldvaluelist"].contains(&fun.as_str()) {
                p.next();
                let e = p.expr()?;
                let m = match (&e, fun.as_str()) {
                    (Expr::Field(n, _), "fieldvaluelist") => n.clone(),
                    _ => ev(&e)?.text(),
                };
                if fun == "fieldvaluelist" {
                    vals.extend(field_values(&self.st, &m));
                } else {
                    vals.extend(self.st.resolver.glob(&m, fun == "dirlist")?.into_iter().map(|x| Value::str(x.0)));
                }
            } else {
                vals.push(ev(&p.expr()?)?);
            }
            if !p.op(",") {
                break;
            }
        }
        if !p.at_end() {
            return p.unexpected("end of list expected");
        }
        Ok((var, vals))
    }

    fn call(&mut self, r: &Raw) -> R<Flow> {
        let t = self.expand(&r.text, 0)?;
        let mut p = Parser::new(&t);
        let name = p.name().map_err(|e| at(e, r))?;
        let args = if p.is_op("(") {
            let s = t[p.pos()..].trim();
            exprs(s.strip_prefix('(').and_then(|s| s.trim_end_matches(';').trim_end().strip_suffix(')')).unwrap_or(s)).map_err(|e| at(e, r))?
        } else {
            vec![]
        };
        let Some((params, body)) = self.subs.get(&name.to_lowercase()).cloned() else {
            return Err(at(QErr { code: E_SEMANTIC, msg: format!("Undefined subroutine: {name}") }, r));
        };
        if args.len() > params.len() {
            return Err(at(QErr { code: E_SEMANTIC, msg: format!("{name}: {} argument(s) for {} parameter(s)", args.len(), params.len()) }, r));
        }
        if self.depth > 200 {
            return err(E_GENERAL, "Too many nested subroutine calls");
        }
        let mut vals = vec![];
        for a in &args {
            let v = {
                let e = bind(a, &HashMap::new(), &self.st, false)?;
                eval(&e, &Ctx::new(&self.st, &[], false)).map_err(|e| at(e, r))?
            };
            vals.push(v);
        }
        let saved: Vec<Option<Value>> = params.iter().map(|p| self.st.vars.get(p).cloned()).collect();
        for (i, p) in params.iter().enumerate() {
            self.st.set_var(p, vals.get(i).cloned().unwrap_or(Value::Null));
        }
        self.depth += 1;
        let f = self.block(&body);
        self.depth -= 1;
        let out: Vec<Value> = params.iter().map(|p| self.st.vars.get(p).cloned().unwrap_or(Value::Null)).collect();
        for (p, s) in params.iter().zip(saved) {
            match s {
                Some(v) => self.st.set_var(p, v),
                None => {
                    self.st.vars.remove(p);
                }
            }
        }
        // Arguments that are variables are copied back on return.
        for (a, v) in args.iter().zip(out) {
            if let Expr::Field(n, _) = a {
                self.st.set_var(n, v);
            }
        }
        match f? {
            Flow::Exit(w) if w == "script" => Ok(Flow::Exit(w)),
            _ => Ok(Flow::Next),
        }
    }

    // ------------------------------------------------------------ Statements

    /// Runs a statement and applies ErrorMode on failure.
    fn guard(&mut self, r: &Raw) -> R<Flow> {
        self.st.check_cancel()?;
        match self.statement(r) {
            Ok(f) => {
                self.st.vars.insert("ScriptError".into(), Value::num(0.0));
                Ok(f)
            }
            Err(e) => {
                let e = at(e, r);
                let mode = self.st.var("ErrorMode").and_then(|v| self.st.env.num(v)).unwrap_or(1.0);
                if mode != 0.0 || e.code == E_CANCEL {
                    return Err(e);
                }
                self.errors += 1;
                self.pending = None;
                (self.cfg.log)(Level::Error, &format!("Error ignored (ErrorMode=0): {}", e.msg));
                let list = self.st.var("ScriptErrorList").map(|v| v.text()).unwrap_or_default();
                let list = if list.is_empty() { e.msg.clone() } else { format!("{list}\n{}", e.msg) };
                self.st.vars.insert("ScriptErrorList".into(), Value::str(list));
                self.st.vars.insert("ScriptErrorCount".into(), Value::num(self.errors as f64));
                self.st.vars.insert("ScriptError".into(), Value::dual(e.code as f64, e.msg, Kind::Plain));
                Ok(Flow::Next)
            }
        }
    }

    fn statement(&mut self, r: &Raw) -> R<Flow> {
        let text = self.expand(&r.text, 0)?;
        if r.text.trim_start().starts_with("$(") {
            // Include or variable containing whole script text
            if self.depth > 200 {
                return err(E_GENERAL, "Includes nested too deeply");
            }
            // Inner line numbers are those of the included text, not of the script.
            let what = r.text.trim().to_string();
            let outer = |e: QErr| QErr { code: e.code, msg: format!("In {what}: {}", e.msg) };
            let nodes = parse_script(&text, true).map_err(outer)?;
            self.depth += 1;
            let f = self.block(&nodes);
            self.depth -= 1;
            return f.map_err(outer);
        }
        let s = stmt::parse(&text)?;
        self.exec(s)
    }

    fn exec(&mut self, s: Stmt) -> R<Flow> {
        if self.pending.is_some() && !matches!(s, Stmt::Load { .. } | Stmt::Nothing) {
            return err(E_SYNTAX, "A LOAD without a source must be immediately followed by a LOAD or a SELECT");
        }
        match s {
            Stmt::Nothing => {}
            Stmt::Ignored(w) => self.warn(format!("Statement {w} ignored (no effect on the SQL export)")),
            Stmt::Set(n, v) => {
                let v = match v.chars().next() {
                    Some(q @ ('\'' | '"')) if v.len() >= 2 && v.ends_with(q) => {
                        let inner = &v[1..v.len() - 1];
                        let dbl = format!("{q}{q}");
                        if inner.replace(&dbl, "").contains(q) { v.clone() } else { inner.replace(&dbl, &q.to_string()) }
                    }
                    _ => v,
                };
                self.st.set_var(&n, Value::str(v));
            }
            Stmt::Let(n, e) => {
                let v = if e.is_empty() { Value::Null } else { eval_text(&self.st, &e)? };
                self.st.set_var(&n, v);
            }
            Stmt::Trace(t) => self.log(format!("TRACE {t}")),
            Stmt::Cond { when, cond, rest } => {
                let v = eval(&bind(&cond, &HashMap::new(), &self.st, false)?, &Ctx::new(&self.st, &[], false))?;
                if self.st.env.truth(&v) == when {
                    return self.exec(stmt::parse(&rest)?);
                }
            }
            Stmt::Load { label, prefixes, load } => {
                let (label, prefixes, mut chain) = match self.pending.take() {
                    Some(p) => {
                        if !prefixes.is_empty() {
                            return err(E_SYNTAX, "Only the first LOAD of a chain can have a prefix");
                        }
                        p
                    }
                    None => (label, prefixes, vec![]),
                };
                let more = matches!(load.source, Source::Preceding);
                chain.push(*load);
                if more {
                    self.pending = Some((label, prefixes, chain));
                } else {
                    self.load(label, prefixes, chain)?;
                }
            }
            Stmt::DropTables(l) => {
                for t in l {
                    if self.st.maps.remove(&t).is_some() && self.st.table(&t).is_none() {
                        continue;
                    }
                    self.st.table_or_err(&t)?;
                    self.st.tables.retain(|x| x.name != t);
                }
                self.st.last_table = self.st.tables.last().map(|t| t.name.clone());
            }
            Stmt::DropFields(l, from) => {
                for t in &from {
                    self.st.table_or_err(t)?;
                }
                for f in l {
                    let mut hit = false;
                    for t in self.st.tables.iter_mut().filter(|t| from.is_empty() || from.contains(&t.name)) {
                        if let Some(i) = t.col(&f) {
                            hit = true;
                            t.fields.remove(i);
                            Rc::make_mut(&mut t.rows).iter_mut().for_each(|r| {
                                r.remove(i);
                            });
                        }
                    }
                    if !hit {
                        return err(E_FIELD, format!("Field not found: “{f}”"));
                    }
                }
                self.st.tables.retain(|t| !t.fields.is_empty());
            }
            Stmt::RenameTables(r) => {
                let strict = matches!(r, Rename::Pairs(_));
                for (a, b) in self.pairs(r, false)? {
                    if a == b {
                        continue;
                    }
                    if self.st.table(&b).is_some() {
                        return err(E_TABLE, format!("Cannot rename “{a}”: “{b}” already exists"));
                    }
                    if strict {
                        self.st.table_or_err(&a)?;
                    }
                    if let Some(t) = self.st.tables.iter_mut().find(|t| t.name == a) {
                        t.name = b.clone();
                    }
                    if self.st.last_table.as_deref() == Some(&a) {
                        self.st.last_table = Some(b);
                    }
                }
            }
            Stmt::RenameFields(r) => {
                let l = self.pairs(r, true)?;
                // Simultaneous renaming, so that names can be swapped.
                let map: HashMap<String, String> = l.into_iter().collect();
                for t in &self.st.tables {
                    let mut s = HashSet::new();
                    for f in &t.fields {
                        let n = map.get(f).unwrap_or(f);
                        if !s.insert(n) {
                            return err(E_FIELD, format!("Cannot rename: “{n}” would exist twice in “{}”", t.name));
                        }
                    }
                }
                for t in self.st.tables.iter_mut() {
                    for f in t.fields.iter_mut() {
                        if let Some(n) = map.get(f) {
                            *f = n.clone();
                        }
                    }
                }
            }
            Stmt::Alias(l) => self.alias.extend(l),
            Stmt::Qualify(l, on) => self.qualify.extend(l.into_iter().map(|f| (f, on))),
            Stmt::NullAsValue(l, on) => self.null_as.extend(l.into_iter().map(|f| (f, on))),
            Stmt::MapUsing(l, m) => {
                if !self.st.maps.contains_key(&m) {
                    return err(E_TABLE, format!("Mapping table not found: “{m}”"));
                }
                self.map_using.extend(l.into_iter().map(|f| (f, Some(m.clone()))));
            }
            Stmt::Unmap(l) => self.map_using.extend(l.into_iter().map(|f| (f, None))),
            Stmt::Store { fields, table, path, spec } => self.store(&fields, &table, &path, &spec)?,
            Stmt::Directory(d) => {
                self.st.resolver.dir = self.cfg.resolver.base.clone();
                if !d.is_empty() {
                    self.st.resolver.dir = self.st.resolver.resolve(&d)?;
                }
            }
            Stmt::Connect(c) => self.connect(c)?,
            Stmt::Disconnect => {
                self.conn = None;
                self.st.connection = None;
            }
            Stmt::Sleep(e) => {
                let v = eval(&bind(&e, &HashMap::new(), &self.st, false)?, &Ctx::new(&self.st, &[], false))?;
                let ms = self.st.env.num(&v).unwrap_or(0.0).clamp(0.0, 3_600_000.0);
                std::thread::sleep(std::time::Duration::from_millis(ms as u64));
            }
            Stmt::Section(a) => {
                self.access = a;
                if a {
                    self.warn("SECTION ACCESS: access rights tables are not exported".into());
                }
            }
            Stmt::AutoNumber(l, ns) => self.autonumber(&l, ns)?,
            Stmt::CommentTable(l) => {
                for (t, c) in l {
                    self.st.table_or_err(&t)?;
                    self.st.tables.iter_mut().filter(|x| x.name == t).for_each(|x| x.comment = Some(c.clone()));
                }
            }
            Stmt::Execute(c) => {
                if !self.cfg.allow_execute {
                    return err(E_GENERAL, "EXECUTE is disabled for security (use --allow-execute to allow it)");
                }
                self.log(format!("EXECUTE {c}"));
                let sh = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
                let s = std::process::Command::new(sh.0).arg(sh.1).arg(&c).status().ctx(E_GENERAL, "EXECUTE")?;
                if !s.success() {
                    return err(E_GENERAL, format!("EXECUTE failed ({s})"));
                }
            }
        }
        Ok(Flow::Next)
    }

    fn pairs(&self, r: Rename, field: bool) -> R<Vec<(String, String)>> {
        match r {
            Rename::Using(m) => match self.st.maps.get(&m) {
                Some(m) => Ok(m.list.iter().map(|(a, b)| (a.clone(), b.text())).collect()),
                None => err(E_TABLE, format!("Mapping table not found: “{m}”")),
            },
            Rename::Pairs(l) => {
                if let Some((a, _)) = l.iter().find(|(a, _)| field && !self.st.tables.iter().any(|t| t.col(a).is_some())) {
                    return err(E_FIELD, format!("Field not found: “{a}”"));
                }
                Ok(l)
            }
        }
    }

    fn connect(&mut self, c: String) -> R<()> {
        let c = c.split(" (").next().unwrap_or(&c).trim().trim_matches(['\'', '"', '[', ']']).to_string();
        self.st.connection = Some(c.clone());
        let hit = self.cfg.connections.iter().find(|x| x.0.eq_ignore_ascii_case(&c)).or(self.cfg.connections.iter().find(|x| x.0 == "*"));
        match hit.cloned() {
            Some((_, url)) => {
                self.conn = Some(Conn::open(&url)?);
                self.log(format!("Connection “{c}” opened"));
            }
            None => {
                self.conn = None;
                self.warn(format!("Connection “{c}” is not configured: add --connect '{c}=mysql://...' (or sqlite:file.db)"));
            }
        }
        Ok(())
    }

    fn autonumber(&mut self, l: &[String], ns: Option<String>) -> R<()> {
        let mut names: Vec<String> = vec![];
        for t in &self.st.tables {
            for f in &t.fields {
                if !names.contains(f) && l.iter().any(|p| p == f || p.contains(['*', '?']) && wild(f, p)) {
                    names.push(f.clone());
                }
            }
        }
        let mut ids: HashMap<String, HashMap<Key, usize>> = HashMap::new();
        for f in &names {
            let m = ids.entry(ns.clone().unwrap_or_else(|| f.clone())).or_default();
            for t in self.st.tables.iter_mut() {
                let Some(i) = t.col(f) else { continue };
                for r in Rc::make_mut(&mut t.rows).iter_mut().filter(|r| !r[i].is_null()) {
                    let n = m.len() + 1;
                    r[i] = Value::num(*m.entry(r[i].key()).or_insert(n) as f64);
                }
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ LOAD

    fn file_opts(&self) -> Opts<'_> {
        Opts {
            env: &self.st.env,
            verbatim: self.st.var("Verbatim").is_some_and(|v| self.st.env.truth(v)),
            null_interpret: self.st.var("NullInterpret").map(|v| v.text()),
        }
    }

    fn load(&mut self, label: Option<String>, prefixes: Vec<Prefix>, chain: Vec<Load>) -> R<()> {
        if prefixes.iter().any(|p| matches!(p, Prefix::Only)) {
            self.log("  LOAD ignored: ONLY applies only to partial reloads");
            return Ok(());
        }
        let last = chain.last().unwrap().clone();
        if let Source::From(raw, spec) = &last.source {
            let found = self.st.resolver.glob(raw, false)?;
            if found.is_empty() {
                let p = self.st.resolver.resolve(raw).map(|p| p.display().to_string()).unwrap_or_default();
                return err(E_FILE, format!("File not found: {raw} (looked in {p})"));
            }
            let fix: Vec<String> = fix_cols(&last);
            let mut first: Option<String> = None;
            for (shown, path) in found {
                let d = files::read_file(&path, spec, &fix, &self.file_opts())?;
                let base = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.st.cur_file = Some((shown, path));
                let r = self.load_one(label.clone(), &base, &prefixes, &chain, Input { fields: d.fields, rows: Rc::new(d.rows) }, first.as_deref());
                self.st.cur_file = None;
                first = r?.or(first);
            }
            return Ok(());
        }
        let (input, base) = match &last.source {
            Source::Inline(t, spec) => {
                let d = files::read_text(t.trim_start_matches(['\r', '\n', ' ']), spec, &self.file_opts())?;
                (Input { fields: d.fields, rows: Rc::new(d.rows) }, "INLINE".to_string())
            }
            Source::Resident(t) => {
                let x = self.st.table_or_err(t)?;
                (Input { fields: x.fields.clone(), rows: x.rows.clone() }, t.clone())
            }
            Source::Autogenerate(e) => {
                let v = eval(&bind(e, &HashMap::new(), &self.st, false)?, &Ctx::new(&self.st, &[], false))?;
                let n = self.st.env.num(&v).unwrap_or(0.0).max(0.0) as usize;
                (Input { fields: vec![], rows: Rc::new(vec![vec![]; n]) }, "AUTOGENERATE".to_string())
            }
            Source::FromField(t, f, spec) => {
                let x = self.st.table_or_err(t)?;
                let i = x.col(f).ok_or_else(|| QErr { code: E_FIELD, msg: format!("Field not found: “{f}” in “{t}”") })?;
                let lines: Vec<String> = x.rows.iter().map(|r| r[i].text()).collect();
                let d = files::read_text(&lines.join("\n"), spec, &self.file_opts())?;
                (Input { fields: d.fields, rows: Rc::new(d.rows) }, f.clone())
            }
            Source::Sql(sql) => {
                let Some(c) = self.conn.as_mut() else {
                    return err(E_NODB, "SELECT without an open connection. Declare it with --connect NAME=URL");
                };
                let mut d = c.query(sql, &self.st.env)?;
                if let Some(nd) = self.st.vars.get("NullDisplay") {
                    d.rows.iter_mut().flatten().filter(|v| v.is_null()).for_each(|v| *v = nd.clone());
                }
                let toks = crate::expr::lex(sql);
                let from = toks.iter().position(|t| matches!(&t.t, T::Id(s, false) if s.eq_ignore_ascii_case("from")));
                let base = from.and_then(|i| sql_table(&sql[toks[i].end..]));
                (Input { fields: d.fields, rows: Rc::new(d.rows) }, base.unwrap_or("SQL".into()))
            }
            Source::From(..) | Source::Preceding => unreachable!(),
        };
        self.load_one(label, &base, &prefixes, &chain, input, None).map(|_| ())
    }

    /// Returns the name of the table created or added to.
    fn load_one(
        &mut self,
        label: Option<String>,
        base: &str,
        prefixes: &[Prefix],
        chain: &[Load],
        mut input: Input,
        first_file: Option<&str>,
    ) -> R<Option<String>> {
        let plain = |p: &Prefix| matches!(p, Prefix::Concatenate(_) | Prefix::NoConcatenate | Prefix::First(_));
        let simple = prefixes.iter().all(plain);
        let no_concat = prefixes.iter().any(|p| matches!(p, Prefix::NoConcatenate));
        let mut first = None;
        for p in prefixes {
            if let Prefix::First(e) = p {
                let v = eval(&bind(e, &HashMap::new(), &self.st, false)?, &Ctx::new(&self.st, &[], false))?;
                first = Some(self.st.env.num(&v).unwrap_or(0.0).max(0.0) as usize);
            }
        }
        let mut out = None;
        for (i, l) in chain.iter().enumerate().rev() {
            let top = i == 0;
            let mut row_base = 0;
            if top && simple {
                let f = self.final_names(load::output_fields(l, &input.fields)?, label.as_deref().unwrap_or(base))?;
                if let Some(t) = self.target(prefixes, &f, no_concat, first_file)? {
                    row_base = self.st.tables[t].rows.len();
                }
            }
            let o = RunOpts { top, row_base, first: if top { first } else { None } };
            let r = load::run(&self.st, l, &input, &o)?;
            if top {
                out = Some(r);
            } else {
                input = Input { fields: r.fields, rows: Rc::new(r.rows) };
            }
        }
        let mut d = out.unwrap();
        let name = label.clone().unwrap_or_else(|| base.to_string());
        let mapping = prefixes.iter().any(|p| matches!(p, Prefix::Mapping));

        // Transformation prefixes, from the closest to the LOAD to the farthest
        for p in prefixes.iter().rev() {
            d = match p {
                Prefix::Crosstable(a, v, n) => load::crosstable(d, a, v, *n),
                Prefix::Hierarchy(a) => load::hierarchy(d, a)?,
                Prefix::HierarchyBelongsTo(a) => load::hierarchy_belongs(d, a)?,
                Prefix::IntervalMatch(a) => load::interval_match(&self.st, d, a)?,
                Prefix::Sample(e) => {
                    let v = eval(&bind(e, &HashMap::new(), &self.st, false)?, &Ctx::new(&self.st, &[], false))?;
                    let k = self.st.env.num(&v).unwrap_or(1.0);
                    d.rows.retain(|_| self.st.rand() < k);
                    d
                }
                _ => d,
            };
        }
        if mapping {
            if d.fields.len() != 2 {
                return err(E_SEMANTIC, format!("MAPPING LOAD expects exactly two fields ({} given)", d.fields.len()));
            }
            let Some(label) = label else { return err(E_SYNTAX, "MAPPING LOAD without a table label") };
            let m = self.st.maps.entry(label.clone()).or_default();
            for r in d.rows {
                if let std::collections::hash_map::Entry::Vacant(e) = m.map.entry(r[0].key()) {
                    e.insert(r[1].clone());
                    m.list.push((r[0].text(), r[1].clone()));
                }
            }
            let n = m.list.len();
            self.log(format!("  {label} (mapping): {n} entries"));
            return Ok(None);
        }
        if prefixes.iter().any(|p| matches!(p, Prefix::Generic)) {
            for (a, mut t) in load::generic(d)? {
                self.finish_values(&mut t, &name)?;
                self.put(format!("{name}.{a}"), t, true)?;
            }
            return Ok(None);
        }
        self.finish_values(&mut d, &name)?;
        if self.access {
            return Ok(None);
        }
        for p in prefixes {
            match p {
                Prefix::Join(k, t) => return self.join(*k, t.as_deref(), d).map(Some),
                Prefix::Keep(k, t) => {
                    let i = self.table_or_last(t.as_deref())?;
                    let left = &self.st.tables[i];
                    let (l, r) = load::keep(&Output2(&left.fields, &left.rows), &d, *k);
                    if let Some(l) = l {
                        self.st.tables[i].rows = Rc::new(l);
                    }
                    if let Some(r) = r {
                        d.rows = r;
                    }
                    return self.put(name, d, true).map(Some);
                }
                Prefix::Merge { seq, var, keys } => {
                    return self.merge(name, d, seq.as_deref(), var.as_deref(), keys, prefixes).map(Some)
                }
                _ => {}
            }
        }
        if let Some(i) = self.target(prefixes, &d.fields, no_concat, first_file)? {
            return self.append(i, d).map(Some);
        }
        self.put(name, d, true).map(Some)
    }

    fn table_or_last(&self, t: Option<&str>) -> R<usize> {
        let n = match t {
            Some(t) => t.to_string(),
            None => match &self.st.last_table {
                Some(t) => t.clone(),
                None => return err(E_TABLE, "No table loaded yet for JOIN, KEEP or CONCATENATE"),
            },
        };
        self.st.table_or_err(&n)?;
        Ok(self.st.tables.iter().position(|x| x.name == n).unwrap())
    }

    /// Table to add to: explicit CONCATENATE, or same fields.
    fn target(&self, prefixes: &[Prefix], fields: &[String], no_concat: bool, first_file: Option<&str>) -> R<Option<usize>> {
        for p in prefixes {
            if let Prefix::Concatenate(t) = p {
                return self.table_or_last(t.as_deref()).map(Some);
            }
        }
        let pos = |f: &dyn Fn(&Table) -> bool| self.st.tables.iter().position(|t| f(t) && same_fields(&t.fields, fields));
        if no_concat {
            return Ok(first_file.and_then(|n| pos(&|t| t.name == n)));
        }
        Ok(pos(&|_| true))
    }

    /// ALIAS then QUALIFY.
    fn final_names(&self, f: Vec<String>, table: &str) -> R<Vec<String>> {
        Ok(f.into_iter()
            .map(|n| {
                let n = self.alias.get(&n).cloned().unwrap_or(n);
                if rule(&self.qualify, &n) { format!("{table}.{n}") } else { n }
            })
            .collect())
    }

    /// Last step before storage: names, MAP ... USING, NULLASVALUE.
    fn finish_values(&self, d: &mut Output, table: &str) -> R<()> {
        let null_value = self.st.var("NullValue").cloned().unwrap_or(Value::str(""));
        for (i, f) in d.fields.iter().enumerate() {
            let m = self.map_using.iter().rev().find(|(p, _)| p == f || p.contains(['*', '?']) && wild(f, p));
            if let Some(m) = m.and_then(|m| m.1.as_ref()).and_then(|m| self.st.maps.get(m)) {
                for r in d.rows.iter_mut() {
                    if let Some(v) = m.map.get(&r[i].key()) {
                        r[i] = v.clone();
                    }
                }
            }
            if rule(&self.null_as, f) {
                d.rows.iter_mut().filter(|r| r[i].is_null()).for_each(|r| r[i] = null_value.clone());
            }
        }
        d.fields = self.final_names(std::mem::take(&mut d.fields), table)?;
        Ok(())
    }

    fn put(&mut self, name: String, d: Output, report: bool) -> R<String> {
        let mut n = name.clone();
        let mut k = 0;
        while self.st.table(&n).is_some() {
            k += 1;
            n = format!("{name}-{k}");
        }
        if report {
            self.log(format!("  {n}: {} rows, {} fields", d.rows.len(), d.fields.len()));
        }
        self.st.tables.push(Table { name: n.clone(), fields: d.fields, rows: Rc::new(d.rows), comment: None });
        self.st.last_table = Some(n.clone());
        Ok(n)
    }

    fn append(&mut self, i: usize, d: Output) -> R<String> {
        let t = &mut self.st.tables[i];
        let added = d.rows.len();
        let mut map = Vec::with_capacity(d.fields.len());
        for f in &d.fields {
            map.push(t.col(f).unwrap_or_else(|| {
                t.fields.push(f.clone());
                t.fields.len() - 1
            }));
        }
        let w = t.fields.len();
        let rows = Rc::make_mut(&mut t.rows);
        rows.iter_mut().for_each(|r| r.resize(w, Value::Null));
        rows.extend(d.rows.into_iter().map(|r| {
            let mut o = vec![Value::Null; w];
            r.into_iter().zip(&map).for_each(|(v, k)| o[*k] = v);
            o
        }));
        let (n, total) = (t.name.clone(), rows.len());
        self.log(format!("  {n} << {added} rows added ({total} in total)"));
        self.st.last_table = Some(n.clone());
        Ok(n)
    }

    fn join(&mut self, k: Join, t: Option<&str>, d: Output) -> R<String> {
        let i = self.table_or_last(t)?;
        let left = &self.st.tables[i];
        let n = left.name.clone();
        if !left.fields.iter().any(|f| d.fields.contains(f)) && left.rows.len() > 1 && d.rows.len() > 1 {
            (self.cfg.log)(Level::Warn, &format!("JOIN with “{n}” without a common field: Cartesian product"));
        }
        let r = load::join(&Output2(&left.fields, &left.rows), &d, k);
        self.log(format!("  {n} (join): {} rows, {} fields", r.rows.len(), r.fields.len()));
        let t = &mut self.st.tables[i];
        t.fields = r.fields;
        t.rows = Rc::new(r.rows);
        Ok(n)
    }

    fn merge(&mut self, name: String, d: Output, seq: Option<&str>, var: Option<&str>, keys: &[String], prefixes: &[Prefix]) -> R<String> {
        let fields = d.fields[1..].to_vec();
        let i = match self.target(prefixes, &fields, false, None)? {
            Some(i) => i,
            None => {
                let n = self.put(name, Output { fields: fields.clone(), rows: vec![] }, false)?;
                self.table_or_last(Some(&n))?
            }
        };
        let col = |f: &str| {
            fields.iter().position(|x| x == f).ok_or_else(|| QErr { code: E_FIELD, msg: format!("MERGE: field not found “{f}”") })
        };
        let kc: Vec<usize> = keys.iter().map(|k| col(k)).collect::<R<_>>()?;
        let sc = seq.map(col).transpose()?;
        let mut ops: Vec<(String, Row)> = d.rows.into_iter().map(|mut r| (r.remove(0).text().to_lowercase(), r)).collect();
        let num = |v: &Value| self.st.env.num(v).unwrap_or(f64::MIN);
        let mut max: Option<(f64, Value)> = None;
        if let Some(s) = sc {
            ops.sort_by(|a, b| num(&a.1[s]).total_cmp(&num(&b.1[s])));
            max = ops.last().map(|r| (num(&r.1[s]), r.1[s].clone()));
        }
        let t = &mut self.st.tables[i];
        let map: Vec<usize> = fields
            .iter()
            .map(|f| {
                t.col(f).unwrap_or_else(|| {
                    t.fields.push(f.clone());
                    t.fields.len() - 1
                })
            })
            .collect();
        let w = t.fields.len();
        let mut rows: Vec<Option<Row>> = t
            .rows
            .iter()
            .map(|r| {
                let mut r = r.clone();
                r.resize(w, Value::Null);
                Some(r)
            })
            .collect();
        let mut ix: HashMap<Vec<Key>, Vec<usize>> = HashMap::new();
        for (n, r) in rows.iter().enumerate() {
            let k = kc.iter().map(|c| r.as_ref().unwrap()[map[*c]].key()).collect();
            ix.entry(k).or_insert_with(Vec::new).push(n);
        }
        let count = ops.len();
        for (op, r) in ops {
            let k: Vec<Key> = kc.iter().map(|c| r[*c].key()).collect();
            let hits = ix.remove(&k).unwrap_or_default();
            match op.chars().next() {
                Some('d') => hits.iter().for_each(|h| rows[*h] = None),
                Some('u') if !hits.is_empty() => {
                    for h in &hits {
                        let o = rows[*h].as_mut().unwrap();
                        r.iter().zip(&map).for_each(|(v, m)| o[*m] = v.clone());
                    }
                    ix.insert(k, hits);
                }
                Some('i' | 'u') => {
                    hits.iter().for_each(|h| rows[*h] = None);
                    let mut o = vec![Value::Null; w];
                    r.into_iter().zip(&map).for_each(|(v, m)| o[*m] = v);
                    rows.push(Some(o));
                    ix.insert(k, vec![rows.len() - 1]);
                }
                _ => return err(E_SEMANTIC, format!("MERGE: unknown operation “{op}” (Insert, Update or Delete)")),
            }
        }
        t.rows = Rc::new(rows.into_iter().flatten().collect());
        let n = t.name.clone();
        self.st.last_table = Some(n.clone());
        if let (Some(v), Some((_, m))) = (var, max) {
            self.st.set_var(v, m);
        }
        self.log(format!("  {n} (merge): {count} operations"));
        Ok(n)
    }

    // ------------------------------------------------------------ STORE

    fn store(&mut self, fields: &[(String, String)], table: &str, path: &str, spec: &Spec) -> R<()> {
        let t = self.st.table_or_err(table)?;
        let mut cols = vec![];
        for (f, a) in fields {
            if f == "*" {
                cols.extend(t.fields.iter().cloned().enumerate());
            } else {
                let i = t.col(f).ok_or_else(|| QErr { code: E_FIELD, msg: format!("Field not found: “{f}” in “{table}”") })?;
                cols.push((i, a.clone()));
            }
        }
        let p = self.st.resolver.resolve(path)?;
        if let Some(d) = p.parent().filter(|d| !d.as_os_str().is_empty() && !d.is_dir()) {
            return err(E_FILE, format!("STORE: folder {} does not exist", d.display()));
        }
        if matches!(spec.format.as_str(), "txt" | "csv") {
            let d = &spec.delim;
            let q = |s: String| {
                if s.contains(d.as_str()) || s.contains(['"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
            };
            let mut o = String::from("\u{feff}");
            o += &cols.iter().map(|c| q(c.1.clone())).collect::<Vec<_>>().join(d);
            o += "\r\n";
            for r in t.rows.iter() {
                o += &cols.iter().map(|c| q(r[c.0].text())).collect::<Vec<_>>().join(d);
                o += "\r\n";
            }
            std::fs::write(&p, o).ctx(E_FILE, format!("Writing {}", p.display()))?;
        } else if spec.format.is_empty() || spec.format == "qvd" {
            let x = Table {
                name: t.name.clone(),
                fields: cols.iter().map(|c| c.1.clone()).collect(),
                rows: Rc::new(t.rows.iter().map(|r| cols.iter().map(|c| r[c.0].clone()).collect()).collect()),
                comment: None,
            };
            crate::qvd::write(&p, &x, &self.st.env)?;
        } else {
            return err(E_FORMAT, format!("STORE: unsupported format “{}”", spec.format));
        }
        self.log(format!("  STORE {table} -> {}", p.display()));
        Ok(())
    }
}

fn at(mut e: QErr, r: &Raw) -> QErr {
    if !e.msg.starts_with("Line ") {
        let s: String = r.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(110).collect();
        e.msg = format!("Line {}: {}\n    > {s}", r.line, e.msg);
    }
    e
}

/// Name of the table after FROM: `db`.`table`, "t", [t], schema.t
fn sql_table(s: &str) -> Option<String> {
    let mut rest = s.trim_start();
    loop {
        let close = match rest.chars().next()? {
            '`' => Some('`'),
            '"' => Some('"'),
            '[' => Some(']'),
            _ => None,
        };
        let (name, after) = match close {
            Some(q) => rest[1..].split_once(q)?,
            None => rest.split_at(rest.find(|c: char| c.is_whitespace() || ".,;()".contains(c)).unwrap_or(rest.len())),
        };
        match after.trim_start().strip_prefix('.') {
            Some(r) => rest = r.trim_start(),
            None => return Some(name.trim().to_string()).filter(|n| !n.is_empty()),
        }
    }
}

/// Arguments separated by top-level commas.
fn split_args(s: &str) -> Vec<String> {
    let (mut v, mut cur, mut d, mut q) = (vec![], String::new(), 0, None);
    for c in s.chars() {
        match (q, c) {
            (Some(x), _) if x == c => q = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => q = Some(c),
            (None, '(') => d += 1,
            (None, ')') => d -= 1,
            (None, ',') if d == 0 => {
                v.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    v.push(cur);
    v
}

fn exprs(s: &str) -> R<Vec<Expr>> {
    if s.trim().is_empty() {
        return Ok(vec![]);
    }
    let mut p = Parser::new(s);
    let mut v = vec![];
    loop {
        v.push(p.expr()?);
        if !p.op(",") {
            break;
        }
    }
    if p.at_end() { Ok(v) } else { p.unexpected("“,” expected") }
}

fn fix_cols(l: &Load) -> Vec<String> {
    let mut v: Vec<String> = vec![];
    let mut add = |e: &Expr| {
        e.walk(&mut |x| {
            if let Expr::Field(n, false) = x {
                if n.starts_with('@') && n.contains(':') && !v.contains(n) {
                    v.push(n.clone());
                }
            }
        })
    };
    for i in &l.items {
        if let Item::Field { e, .. } = i {
            add(e);
        }
    }
    l.filter.iter().chain(&l.while_).chain(&l.group).for_each(add);
    v
}

/// Static analysis: syntax errors and unknown functions, without running anything.
pub fn check(text: &str) -> R<Vec<String>> {
    let nodes = parse_script(text, true)?;
    let mut out = vec![];
    visit(&nodes, &mut out);
    Ok(out)
}
fn visit(nodes: &[Node], out: &mut Vec<String>) {
    let cond = |r: &Raw, out: &mut Vec<String>| {
        if !r.text.contains("$(") {
            match parse_expr(&r.text) {
                Ok(e) => unknown(&e, r, out),
                Err(e) => out.push(at(e, r).msg),
            }
        }
    };
    for n in nodes {
        match n {
            Node::Stmt(r) if r.text.contains("$(") => {}
            Node::Stmt(r) => match stmt::parse(&r.text) {
                Err(e) => out.push(at(e, r).msg),
                Ok(Stmt::Let(_, e)) if !e.is_empty() => match parse_expr(&e) {
                    Ok(e) => unknown(&e, r, out),
                    Err(e) => out.push(at(e, r).msg),
                },
                Ok(Stmt::Load { load, .. }) => {
                    for i in &load.items {
                        if let Item::Field { e, .. } = i {
                            unknown(e, r, out);
                        }
                    }
                    load.filter.iter().chain(&load.while_).for_each(|e| unknown(e, r, out));
                }
                _ => {}
            },
            Node::If(a) => a.iter().for_each(|(c, b)| {
                if let Some(c) = c {
                    cond(c, out);
                }
                visit(b, out)
            }),
            Node::Switch(_, a) => a.iter().for_each(|x| visit(&x.1, out)),
            Node::For(_, b) | Node::ForEach(_, b) | Node::Sub(_, b) | Node::Do { body: b, .. } => visit(b, out),
            Node::Call(_) | Node::Exit(..) => {}
        }
    }
}
fn unknown(e: &Expr, r: &Raw, out: &mut Vec<String>) {
    e.walk(&mut |x| {
        if let Expr::Call { name, .. } = x {
            if !crate::funcs::known(name) {
                out.push(format!("Line {}: unsupported function {name}()", r.line));
            }
        }
    });
}

#[test]
fn nom_de_table_sql() {
    for (s, w) in [(" a.`b c` x", Some("b c")), (" [dbo].[T]", Some("T")), (" t;", Some("t")), (" (select 1) x", None), (" \"s\" . \"t\"", Some("t"))] {
        assert_eq!(sql_table(s).as_deref(), w, "{s}");
    }
}
