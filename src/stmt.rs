//! Parsing of regular statements (after $ expansion).
use crate::expr::{Expr, Parser, T};
use crate::files::Spec;
use crate::value::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Join {
    Inner,
    Left,
    Right,
    Outer,
}

#[derive(Debug, Clone)]
pub enum Prefix {
    Concatenate(Option<String>),
    NoConcatenate,
    Join(Join, Option<String>),
    Keep(Join, Option<String>),
    Mapping,
    Crosstable(String, String, usize),
    Generic,
    Hierarchy(Vec<String>),
    HierarchyBelongsTo(Vec<String>),
    IntervalMatch(Vec<String>),
    First(Expr),
    Sample(Expr),
    Merge { seq: Option<String>, var: Option<String>, keys: Vec<String> },
    /// Partial load only: ignored during a full reload
    Only,
}

#[derive(Debug, Clone)]
pub enum Item {
    Star,
    Field { e: Expr, name: String },
}

#[derive(Debug, Clone)]
pub enum Source {
    From(String, Spec),
    FromField(String, String, Spec),
    Inline(String, Spec),
    Resident(String),
    Autogenerate(Expr),
    Sql(String),
    Preceding,
}

#[derive(Debug, Clone)]
pub struct Load {
    pub distinct: bool,
    pub items: Vec<Item>,
    pub source: Source,
    pub filter: Option<Expr>,
    pub while_: Option<Expr>,
    pub group: Vec<Expr>,
    pub order: Vec<(Expr, bool)>,
}

#[derive(Debug, Clone)]
pub enum Rename {
    Using(String),
    Pairs(Vec<(String, String)>),
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Nothing,
    Ignored(String),
    Set(String, String),
    Let(String, String),
    Trace(String),
    Load { label: Option<String>, prefixes: Vec<Prefix>, load: Box<Load> },
    DropTables(Vec<String>),
    DropFields(Vec<String>, Vec<String>),
    RenameTables(Rename),
    RenameFields(Rename),
    Alias(Vec<(String, String)>),
    Qualify(Vec<String>, bool),
    NullAsValue(Vec<String>, bool),
    MapUsing(Vec<String>, String),
    Unmap(Vec<String>),
    Store { fields: Vec<(String, String)>, table: String, path: String, spec: Spec },
    Directory(String),
    Connect(String),
    Disconnect,
    Sleep(Expr),
    Section(bool),
    AutoNumber(Vec<String>, Option<String>),
    CommentTable(Vec<(String, String)>),
    Execute(String),
    Cond { when: bool, cond: Expr, rest: String },
}

fn paren_names(p: &mut Parser) -> R<Vec<String>> {
    p.expect_op("(")?;
    let mut v = vec![];
    while !p.op(")") {
        if p.is_op(",") {
            v.push(String::new());
        } else {
            v.push(p.name()?);
        }
        if !p.op(",") && !p.is_op(")") {
            return p.unexpected("“,” or “)” expected");
        }
    }
    Ok(v)
}

fn opt_table(p: &mut Parser) -> R<Option<String>> {
    if p.op("(") {
        let n = p.name()?;
        p.expect_op(")")?;
        return Ok(Some(n));
    }
    Ok(None)
}

pub fn parse(text: &str) -> R<Stmt> {
    let mut p = Parser::new(text);
    if p.at_end() {
        return Ok(Stmt::Nothing);
    }
    // “Table:” label, possibly several words
    let mut label = None;
    let mut k = 0;
    while matches!(p.peek_at(k), T::Id(..) | T::Str(_) | T::Num(_)) {
        k += 1;
    }
    // TRACE and REM take free text, which may contain “:”
    let free = k > 1 && matches!(p.peek_at(0), T::Id(w, false) if ["trace", "rem"].contains(&w.to_lowercase().as_str()));
    if k > 0 && !free && matches!(p.peek_at(k), T::Op(":")) {
        let end = p.toks[k].end;
        if !text[end..].starts_with(['/', '\\']) {
            // “NoConcatenate Table: LOAD”: the prefix may come before the label
            if let (T::Id(w, false), true) = (p.peek_at(0), k > 1) {
                if ["noconcatenate", "mapping", "generic", "first"].contains(&w.to_lowercase().as_str()) {
                    let (a, b, c) = (p.toks[0].end, p.toks[k - 1].end, p.toks[k].end);
                    return parse(&format!("{}: {} {}", text[a..b].trim(), &text[..a], &text[c..]));
                }
            }
            label = Some(if k == 1 { p.name()? } else { text[p.toks[0].start..p.toks[k - 1].end].to_string() });
            p.i = k + 1;
            if p.at_end() {
                return Ok(Stmt::Nothing);
            }
        }
    }
    if label.is_none() {
        // Assignment: [LET|SET] name = ...
        let (kind, at) = if p.is_kw("let") { ("let", 1) } else if p.is_kw("set") { ("set", 1) } else { ("", 0) };
        let mut j = at;
        while !matches!(p.peek_at(j), T::Op("=") | T::End) && j < at + 6 {
            j += 1;
        }
        if matches!(p.peek_at(j), T::Op("=")) && (!kind.is_empty() || j == 1) {
            let name = match p.peek_at(at) {
                T::Id(s, _) | T::Str(s) if j == at + 1 => s.clone(),
                _ => text[p.toks[at].start..p.toks[j].start].trim().to_string(),
            };
            let rhs = text[p.toks[j].end..].trim().to_string();
            return Ok(if kind == "set" { Stmt::Set(name, rhs) } else { Stmt::Let(name, rhs) });
        }
        if kind == "let" || kind == "set" {
            return p.unexpected("assignment “name = value” expected");
        }
    }
    let start = p.pos();
    let rest_of = |p: &Parser| text[p.pos()..].trim().to_string();
    let w = match p.peek() {
        T::Id(s, false) => s.to_lowercase(),
        _ => return p.unexpected("statement expected"),
    };
    let tables_kw = |p: &mut Parser| p.kw("table") || p.kw("tables");
    let fields_kw = |p: &mut Parser| p.kw("field") || p.kw("fields");
    let finish = |p: &Parser, s: Stmt| if p.at_end() { Ok(s) } else { p.unexpected("end of statement expected") };
    match w.as_str() {
        "rem" => return Ok(Stmt::Nothing),
        "trace" => {
            p.next();
            return Ok(Stmt::Trace(text[start + 5..].trim().to_string()));
        }
        "when" | "unless" => {
            p.next();
            let cond = p.expr()?;
            let l = label.map(|l| format!("[{}]: ", l.replace(']', "]]"))).unwrap_or_default();
            return Ok(Stmt::Cond { when: w == "when", cond, rest: format!("{l}{}", rest_of(&p)) });
        }
        "drop" => {
            p.next();
            if tables_kw(&mut p) {
                let l = p.name_list()?;
                return finish(&p, Stmt::DropTables(l));
            }
            if fields_kw(&mut p) {
                let l = p.name_list()?;
                let from = if p.kw("from") { p.name_list()? } else { vec![] };
                return finish(&p, Stmt::DropFields(l, from));
            }
            return p.unexpected("TABLE or FIELD expected");
        }
        "rename" => {
            p.next();
            let t = tables_kw(&mut p);
            if !t && !fields_kw(&mut p) {
                return p.unexpected("TABLE or FIELD expected");
            }
            let r = if p.kw("using") {
                Rename::Using(p.name()?)
            } else {
                let mut v = vec![];
                loop {
                    let a = p.name()?;
                    if !p.kw("to") {
                        return p.unexpected("TO expected");
                    }
                    v.push((a, p.name()?));
                    if !p.op(",") {
                        break;
                    }
                }
                Rename::Pairs(v)
            };
            return finish(&p, if t { Stmt::RenameTables(r) } else { Stmt::RenameFields(r) });
        }
        "alias" => {
            p.next();
            let mut v = vec![];
            loop {
                let a = p.name()?;
                if !p.kw("as") {
                    return p.unexpected("AS expected");
                }
                v.push((a, p.name()?));
                if !p.op(",") {
                    break;
                }
            }
            return finish(&p, Stmt::Alias(v));
        }
        "qualify" | "unqualify" | "nullasvalue" | "nullasnull" | "unmap" => {
            p.next();
            let l = if p.at_end() { vec!["*".into()] } else { p.name_list()? };
            return finish(
                &p,
                match w.as_str() {
                    "qualify" => Stmt::Qualify(l, true),
                    "unqualify" => Stmt::Qualify(l, false),
                    "nullasvalue" => Stmt::NullAsValue(l, true),
                    "nullasnull" => Stmt::NullAsValue(l, false),
                    _ => Stmt::Unmap(l),
                },
            );
        }
        "map" => {
            p.next();
            let l = p.name_list()?;
            if !p.kw("using") {
                return p.unexpected("USING expected");
            }
            let m = p.name()?;
            return finish(&p, Stmt::MapUsing(l, m));
        }
        "store" => {
            p.next();
            let mut fields = vec![];
            let mut table = String::new();
            loop {
                if p.op("*") {
                    fields.push(("*".into(), "*".into()));
                } else {
                    let n = p.name()?;
                    let a = if p.kw("as") { p.name()? } else { n.clone() };
                    fields.push((n, a));
                }
                if !p.op(",") {
                    break;
                }
            }
            if p.kw("from") {
                table = p.name()?;
            }
            if !p.kw("into") {
                return p.unexpected("INTO expected");
            }
            if table.is_empty() {
                table = fields.pop().map(|f| f.0).unwrap_or_default();
                fields = vec![("*".into(), "*".into())];
            }
            let path = p.path()?;
            let spec = Spec::parse(&mut p)?;
            return finish(&p, Stmt::Store { fields, table, path, spec });
        }
        "directory" => {
            p.next();
            return Ok(Stmt::Directory(if p.at_end() { String::new() } else { p.path()? }));
        }
        "lib" | "odbc" | "oledb" | "custom" | "connect" => {
            while !p.at_end() && !p.kw("connect") {
                p.next();
            }
            p.kw("to");
            return Ok(Stmt::Connect(match p.peek() {
                T::Id(s, true) | T::Str(s) => s.clone(),
                _ => rest_of(&p),
            }));
        }
        "disconnect" => return Ok(Stmt::Disconnect),
        "sleep" => {
            p.next();
            let e = p.expr()?;
            return finish(&p, Stmt::Sleep(e));
        }
        "section" => {
            p.next();
            if p.kw("access") {
                return Ok(Stmt::Section(true));
            }
            if p.kw("application") {
                return Ok(Stmt::Section(false));
            }
            return p.unexpected("ACCESS or APPLICATION expected");
        }
        "autonumber" => {
            p.next();
            let l = p.name_list()?;
            let u = if p.kw("using") { Some(p.name()?) } else { None };
            return finish(&p, Stmt::AutoNumber(l, u));
        }
        "comment" => {
            p.next();
            if p.kw("on") {}
            let t = tables_kw(&mut p);
            if !t {
                return Ok(Stmt::Ignored("COMMENT FIELD".into()));
            }
            if p.is_kw("using") {
                return Ok(Stmt::Ignored("COMMENT TABLE USING".into()));
            }
            let l = p.name_list()?;
            if !p.kw("with") {
                return p.unexpected("WITH expected");
            }
            let c = p.name()?;
            return Ok(Stmt::CommentTable(l.into_iter().map(|t| (t, c.clone())).collect()));
        }
        "execute" => {
            p.next();
            return Ok(Stmt::Execute(rest_of(&p)));
        }
        "tag" | "untag" | "search" | "loosen" | "flushlog" | "star" | "derive" | "declare" | "force" => {
            return Ok(Stmt::Ignored(w.to_uppercase()));
        }
        "binary" | "direct" | "sqltables" | "sqlcolumns" | "sqltypes" => {
            return err(E_SEMANTIC, format!("Unsupported statement: {}", w.to_uppercase()));
        }
        _ => {}
    }

    let mut prefixes = vec![];
    loop {
        let w = match p.peek() {
            T::Id(s, false) => s.to_lowercase(),
            _ => return p.unexpected("LOAD or SELECT expected"),
        };
        match w.as_str() {
            "load" | "select" => {
                let load = if w == "select" {
                    sql_load(rest_of(&p))
                } else {
                    p.next();
                    parse_load(&mut p)?
                };
                return Ok(Stmt::Load { label, prefixes, load: Box::new(load) });
            }
            "sql" => {
                p.next();
                return Ok(Stmt::Load { label, prefixes, load: Box::new(sql_load(rest_of(&p))) });
            }
            _ => {}
        }
        p.next();
        let joined = |p: &mut Parser, j: Join| -> R<Prefix> {
            if p.kw("join") {
                Ok(Prefix::Join(j, opt_table(p)?))
            } else if p.kw("keep") {
                Ok(Prefix::Keep(j, opt_table(p)?))
            } else {
                p.unexpected("JOIN or KEEP expected")
            }
        };
        let pf = match w.as_str() {
            "concatenate" => Prefix::Concatenate(opt_table(&mut p)?),
            "noconcatenate" => Prefix::NoConcatenate,
            "inner" => joined(&mut p, Join::Inner)?,
            "left" => joined(&mut p, Join::Left)?,
            "right" => joined(&mut p, Join::Right)?,
            "outer" => joined(&mut p, Join::Outer)?,
            "join" => Prefix::Join(Join::Outer, opt_table(&mut p)?),
            "mapping" => Prefix::Mapping,
            "generic" => Prefix::Generic,
            "crosstable" => {
                p.expect_op("(")?;
                let a = p.name()?;
                p.expect_op(",")?;
                let d = p.name()?;
                let n = if p.op(",") {
                    match p.next() {
                        T::Num(n) => n as usize,
                        _ => return p.unexpected("number expected"),
                    }
                } else {
                    1
                };
                p.expect_op(")")?;
                Prefix::Crosstable(a, d, n)
            }
            "hierarchy" => Prefix::Hierarchy(paren_names(&mut p)?),
            "hierarchybelongsto" => Prefix::HierarchyBelongsTo(paren_names(&mut p)?),
            "intervalmatch" => Prefix::IntervalMatch(paren_names(&mut p)?),
            "first" => Prefix::First(p.expr()?),
            "sample" => Prefix::Sample(p.expr()?),
            "buffer" => {
                if p.op("(") {
                    while !p.op(")") && !p.at_end() {
                        p.next();
                    }
                }
                continue;
            }
            "add" | "replace" => continue,
            "only" => Prefix::Only,
            "merge" => {
                let only = p.kw("only");
                let (mut seq, mut var) = (None, None);
                if p.op("(") {
                    seq = Some(p.name()?);
                    if p.op(",") {
                        var = Some(p.name()?);
                    }
                    p.expect_op(")")?;
                }
                if !p.kw("on") {
                    return p.unexpected("ON expected");
                }
                let keys = p.name_list()?;
                if only {
                    prefixes.push(Prefix::Only);
                }
                Prefix::Merge { seq, var, keys }
            }
            _ => {
                p.i -= 1;
                return p.unexpected("unknown statement");
            }
        };
        prefixes.push(pf);
    }
}

fn sql_load(sql: String) -> Load {
    Load {
        distinct: false,
        items: vec![Item::Star],
        source: Source::Sql(sql),
        filter: None,
        while_: None,
        group: vec![],
        order: vec![],
    }
}

fn parse_load(p: &mut Parser) -> R<Load> {
    let mut l = sql_load(String::new());
    l.source = Source::Preceding;
    l.items.clear();
    l.distinct = p.kw("distinct");
    const CLAUSES: &[&str] =
        &["from", "from_field", "inline", "resident", "autogenerate", "extension", "where", "while", "group", "order"];
    let clause = |p: &Parser| CLAUSES.iter().find(|c| p.is_kw(c)).copied();
    loop {
        if p.at_end() || clause(p).is_some() {
            break; // trailing comma tolerated
        }
        if p.op("*") {
            l.items.push(Item::Star);
        } else {
            let a = p.pos();
            let e = p.expr()?;
            let end = p.toks[p.i - 1].end;
            let name = if p.kw("as") {
                p.name()?
            } else if let Expr::Field(n, _) = &e {
                n.clone()
            } else {
                p.src[a..end].to_string()
            };
            l.items.push(Item::Field { e, name });
        }
        if !p.op(",") {
            break;
        }
    }
    if l.items.is_empty() {
        return p.unexpected("field list expected");
    }
    while !p.at_end() {
        let Some(c) = clause(p) else { return p.unexpected("unknown LOAD clause") };
        p.next();
        match c {
            "from" => {
                let path = p.path()?;
                l.source = Source::From(path, Spec::parse(p)?);
            }
            "from_field" => {
                p.expect_op("(")?;
                let t = p.name()?;
                p.expect_op(",")?;
                let f = p.name()?;
                p.expect_op(")")?;
                l.source = Source::FromField(t, f, Spec::parse(p)?);
            }
            "inline" => {
                let t = match p.next() {
                    T::Id(s, true) | T::Str(s) => s,
                    _ => return p.unexpected("bracketed INLINE data expected"),
                };
                l.source = Source::Inline(t, Spec::parse(p)?);
            }
            "resident" => l.source = Source::Resident(p.name()?),
            "autogenerate" => l.source = Source::Autogenerate(p.expr()?),
            "extension" => return err(E_SEMANTIC, "Server-side extensions (EXTENSION) are not supported"),
            "where" => l.filter = Some(p.expr()?),
            "while" => l.while_ = Some(p.expr()?),
            "group" => {
                if !p.kw("by") {
                    return p.unexpected("BY expected");
                }
                loop {
                    l.group.push(p.expr()?);
                    if !p.op(",") {
                        break;
                    }
                }
            }
            _ => {
                if !p.kw("by") {
                    return p.unexpected("BY expected");
                }
                loop {
                    let e = p.expr()?;
                    let d = p.kw("desc");
                    if !d {
                        p.kw("asc");
                    }
                    l.order.push((e, d));
                    if !p.op(",") {
                        break;
                    }
                }
            }
        }
    }
    Ok(l)
}
