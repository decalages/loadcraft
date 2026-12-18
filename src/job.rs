//! Full run: script, table preview, then SQL save.
use crate::export::{self, Cell, Dialect, DualMode, IfExists, Ty};
use crate::interp::{self, Config, Interp};
pub use crate::interp::{Level, Logger};
use crate::paths::Resolver;
use crate::value::*;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};

#[derive(Debug, Clone)]
pub struct Options {
    pub script: String,
    /// Script location; its folder is the base of relative paths
    pub script_path: PathBuf,
    pub workdir: Option<PathBuf>,
    pub mysql: Option<String>,
    pub sqlite: Option<PathBuf>,
    pub sql: Option<(PathBuf, Dialect)>,
    /// CSV files, one per table
    pub csv: Option<export::Csv>,
    pub if_exists: IfExists,
    pub dual: DualMode,
    pub table_prefix: String,
    /// Tables to export; all of them if the list is empty
    pub tables: Vec<String>,
    pub libs: Vec<(String, String)>,
    pub paths: Vec<(String, String)>,
    pub connections: Vec<(String, String)>,
    pub vars: Vec<(String, String)>,
    pub allow_execute: bool,
    /// Number of rows returned per table
    pub preview: usize,
    /// If set, no file outside this folder is read or written (MCP server)
    pub root: Option<PathBuf>,
}

impl Options {
    pub fn new(script: String, script_path: PathBuf) -> Options {
        Options {
            script,
            script_path,
            workdir: None,
            mysql: None,
            sqlite: None,
            sql: None,
            csv: None,
            if_exists: IfExists::Fail,
            dual: DualMode::Auto,
            table_prefix: String::new(),
            tables: vec![],
            libs: vec![],
            paths: vec![],
            connections: vec![],
            vars: vec![],
            allow_execute: false,
            preview: 0,
            root: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub ty: &'static str,
    pub numeric: bool,
}

/// First rows of a table, as they are saved in SQL.
#[derive(Debug, Clone)]
pub struct Preview {
    pub name: String,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Option<String>>>,
    pub total: usize,
}

#[derive(Debug)]
pub struct Report {
    pub tables: Vec<Preview>,
    /// Errors ignored because of ErrorMode=0
    pub errors: usize,
    /// Destinations written, or the save failure
    pub saved: R<Vec<String>>,
}

impl Report {
    pub fn rows(&self) -> usize {
        self.tables.iter().map(|t| t.total).sum()
    }
}

/// Reads a script. The boolean tells whether the original encoding requires a UTF-8 BOM
/// when writing it back, so that Qlik reads accented characters correctly.
pub fn read_script(p: &Path) -> R<(String, bool)> {
    let b = std::fs::read(p).ctx(E_FILE, format!("Script {}", p.display()))?;
    let bom = b.starts_with(&[0xEF, 0xBB, 0xBF]) || std::str::from_utf8(&b).is_err();
    Ok((crate::files::decode(&b, None)?, bom))
}

pub fn write_script(p: &Path, text: &str, bom: bool) -> R<()> {
    let s = if bom { format!("\u{feff}{text}") } else { text.to_string() };
    std::fs::write(p, s).ctx(E_FILE, format!("Writing {}", p.display()))
}

pub fn check(script: &str) -> R<Vec<String>> {
    interp::check(script)
}

/// Server version, if the connection succeeds.
pub fn test_mysql(url: &str) -> R<String> {
    use mysql::prelude::Queryable;
    let v: Option<String> = crate::db::mysql_open(url)?.query_first("SELECT VERSION()").ctx(E_DB, "MySQL")?;
    Ok(v.unwrap_or_default())
}

/// “NAME=VALUE” lines
pub fn pairs<'a>(lines: impl IntoIterator<Item = &'a str>, what: &str) -> R<Vec<(String, String)>> {
    lines
        .into_iter()
        .map(|s| match s.split_once('=') {
            Some((a, b)) if !a.trim().is_empty() => Ok((a.trim().to_string(), b.trim().to_string())),
            _ => err(E_SYNTAX, format!("{what}: NAME=VALUE expected (got “{s}”)")),
        })
        .collect()
}

pub fn run(o: &Options, log: Logger, cancel: Arc<AtomicBool>) -> R<Report> {
    if let Some(u) = &o.mysql {
        // An access error must show up before a long load, not after it.
        crate::db::mysql_open(u)?;
    }
    let dir = o.script_path.parent().filter(|p| !p.as_os_str().is_empty()).map_or(PathBuf::from("."), |p| p.to_path_buf());
    let base = o.workdir.clone().unwrap_or(dir);
    let root = o.root.as_deref();
    crate::paths::confine(root, &base, &base.display().to_string())?;
    for p in [o.sqlite.as_ref(), o.sql.as_ref().map(|s| &s.0), o.csv.as_ref().map(|c| &c.dir)].into_iter().flatten() {
        crate::paths::confine(root, p, &p.display().to_string())?;
    }
    let dirs = |l: &[(String, String)]| l.iter().map(|(a, b)| (a.clone(), PathBuf::from(b))).collect();
    let mut it = Interp::new(Config {
        resolver: Resolver { dir: base.clone(), base, libs: dirs(&o.libs), maps: dirs(&o.paths), root: o.root.clone() },
        connections: o.connections.clone(),
        vars: o.vars.clone(),
        allow_execute: o.allow_execute,
        script_path: o.script_path.clone(),
        log,
        cancel: cancel.clone(),
    });
    it.run(&o.script)?;
    for t in &o.tables {
        it.st.table_or_err(t)?;
    }
    if !o.tables.is_empty() {
        it.st.tables.retain(|t| o.tables.contains(&t.name));
    }
    let plans = export::plan(&it.st.tables, &o.table_prefix, o.dual);
    let save = || -> R<Vec<String>> {
        let mut done = vec![];
        if let Some((p, d)) = &o.sql {
            export::write_sql(p, &plans, *d, o.if_exists, &cancel)?;
            done.push(format!("SQL file written: {}", p.display()));
        }
        if let Some(c) = &o.csv {
            std::fs::create_dir_all(&c.dir).ctx(E_FILE, format!("Creating folder {}", c.dir.display()))?;
            let files = export::to_csv(c, &plans, o.if_exists, &cancel)?;
            let kind = if c.gzip { "compressed CSV" } else { "CSV" };
            done.push(format!("{} {kind} file(s) written to {}", files.len(), c.dir.display()));
        }
        if let Some(p) = &o.sqlite {
            export::to_sqlite(p, &plans, o.if_exists, &cancel)?;
            done.push(format!("SQLite database written: {}", p.display()));
        }
        if let Some(u) = &o.mysql {
            export::to_mysql(u, &plans, o.if_exists, &cancel)?;
            done.push("Tables saved to MySQL".into());
        }
        Ok(done)
    };
    Ok(Report { saved: save(), errors: it.errors, tables: plans.iter().map(|p| preview(p, o.preview)).collect() })
}

fn preview(p: &export::Plan, n: usize) -> Preview {
    let columns = p
        .cols
        .iter()
        .map(|c| Column {
            name: c.name.clone(),
            ty: match c.ty {
                Ty::Int => "integer",
                Ty::Double => "number",
                Ty::Date => "date",
                Ty::DateTime { .. } => "date and time",
                Ty::Time => "time",
                Ty::Text(_) => "text",
            },
            numeric: matches!(c.ty, Ty::Int | Ty::Double),
        })
        .collect();
    let text = |c| match c {
        Cell::Null => None,
        Cell::Int(i) => Some(i.to_string()),
        Cell::Double(d) => Some(num_text(d)),
        Cell::Text(s) => Some(s),
    };
    let rows = p.table.rows.iter().take(n).map(|r| p.cols.iter().map(|c| text(export::cell(&r[c.src], c.ty))).collect()).collect();
    Preview { name: p.name.clone(), columns, rows, total: p.table.rows.len() }
}
