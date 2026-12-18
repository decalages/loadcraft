//! SQL export: type inference, .sql file (SQLite, PostgreSQL, MySQL),
//! SQLite database and MySQL/MariaDB server.
use crate::date;
use crate::state::{Row, Table};
use crate::value::*;
use clap::ValueEnum;
use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

#[derive(Debug, Clone, Copy, PartialEq, ValueEnum)]
pub enum Dialect {
    Mysql,
    Postgres,
    Sqlite,
}
#[derive(Debug, Clone, Copy, PartialEq, ValueEnum)]
pub enum IfExists {
    /// Refuse if a table already exists
    Fail,
    /// Replace tables with the same name
    Replace,
    /// Append the rows to the existing table
    Append,
}
#[derive(Debug, Clone, Copy, PartialEq, ValueEnum)]
pub enum DualMode {
    /// Number if the displayed form is a number, otherwise text (months, codes such as 007...)
    Auto,
    /// Always the displayed text
    Text,
    /// Always the numeric value
    Num,
    /// Like auto, plus a <field>__num column when the text hides a number
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ty {
    Int,
    Double,
    Date,
    DateTime { ms: bool },
    Time,
    Text(usize),
}

#[derive(Debug, Clone)]
pub struct Col {
    pub name: String,
    pub src: usize,
    pub ty: Ty,
}

/// Value ready for SQL
#[derive(Debug, Clone, PartialEq)]
pub enum Cell {
    Null,
    Int(i64),
    Double(f64),
    Text(String),
}

/// Is the text merely a formatting of the number (1 234.50, 33%, CHF 12)?
fn reads_as_number(t: &str) -> bool {
    let digits: Vec<char> = t.chars().filter(|c| c.is_ascii_digit()).collect();
    let letters = t.chars().filter(|c| c.is_alphabetic() && !matches!(c, 'e' | 'E')).count();
    let lead = t.trim_start_matches(['-', '+', ' ']);
    let zero = lead.len() > 1 && lead.starts_with('0') && lead[1..].starts_with(|c: char| c.is_ascii_digit());
    !digits.is_empty()
        && digits.len() <= 17
        && letters == 0
        && !zero
        && !t.contains(['/', ':', '<', '>', '=', '_', '#'])
        && !lead.trim_end_matches('-').contains('-')
}

fn in_sql_range(n: f64) -> bool {
    // 01.01.0001 .. 31.12.9999
    (-693593.0..2958466.0).contains(&n)
}

pub fn infer(rows: &[Row], i: usize, mode: DualMode) -> Ty {
    let (mut int, mut dbl, mut dt, mut ts, mut tm, mut text, mut ms) = (0, 0, 0, 0, 0, 0, false);
    let mut len = 0;
    for r in rows {
        let v = &r[i];
        match v {
            Value::Null => continue,
            Value::Str(s) if s.is_empty() => continue,
            _ => {}
        }
        let t = v.text();
        len = len.max(t.chars().count());
        if mode == DualMode::Text {
            text += matches!(v, Value::Dual(_) | Value::Str(_)) as usize;
            if let Value::Num(n) = v {
                if n.fract() == 0.0 && n.abs() < 9e15 { int += 1 } else { dbl += 1 }
            }
            continue;
        }
        let mut plain = |n: f64| if n.fract() == 0.0 && n.abs() < 9e15 { int += 1 } else { dbl += 1 };
        match v {
            Value::Num(n) => plain(*n),
            Value::Dual(d) => match d.kind {
                Kind::Date if in_sql_range(d.n) => dt += 1,
                Kind::Timestamp if in_sql_range(d.n) => {
                    ts += 1;
                    ms |= date::split(d.n).1 % 1000 != 0;
                }
                Kind::Time => tm += 1,
                Kind::Interval | Kind::Money | Kind::Date | Kind::Timestamp => plain(d.n),
                Kind::Plain if mode == DualMode::Num || reads_as_number(&d.text) => plain(d.n),
                Kind::Plain => text += 1,
            },
            _ => text += 1,
        }
    }
    let kinds = [int + dbl > 0, dt + ts > 0, tm > 0, text > 0].iter().filter(|x| **x).count();
    if kinds != 1 || text > 0 {
        return Ty::Text(len);
    }
    if tm > 0 {
        Ty::Time
    } else if ts > 0 {
        Ty::DateTime { ms }
    } else if dt > 0 {
        Ty::Date
    } else if dbl > 0 {
        Ty::Double
    } else {
        Ty::Int
    }
}

pub fn cell(v: &Value, ty: Ty) -> Cell {
    let empty = matches!(v, Value::Str(s) if s.is_empty());
    match (v, ty) {
        (Value::Null, _) => Cell::Null,
        (_, Ty::Text(_)) => Cell::Text(v.text().replace('\0', "")),
        _ if empty => Cell::Null,
        _ => {
            let Some(n) = v.raw_num() else { return Cell::Null };
            match ty {
                Ty::Int => Cell::Int(n as i64),
                Ty::Double => Cell::Double(n),
                Ty::Date => Cell::Text(date::iso_date(n)),
                Ty::DateTime { ms } => {
                    let (d, t) = date::split(n);
                    Cell::Text(format!("{} {}", date::iso_date(d as f64), date::iso_time(t, ms)))
                }
                Ty::Time => Cell::Text(date::iso_time(date::split(n).1, false)),
                Ty::Text(_) => unreachable!(),
            }
        }
    }
}

fn clip(s: &str, max: usize) -> String {
    let mut e = s.len().min(max);
    while !s.is_char_boundary(e) {
        e -= 1;
    }
    s[..e].to_string()
}
/// Case-insensitively unique name, within the DBMS length limit.
fn unique(name: &str, seen: &mut HashSet<String>) -> String {
    let base = clip(name.trim(), 60);
    let base = if base.is_empty() { "field".to_string() } else { base };
    let mut n = base.clone();
    let mut k = 1;
    while !seen.insert(n.to_lowercase()) {
        k += 1;
        n = format!("{}_{k}", clip(&base, 56));
    }
    n
}

pub struct Plan<'a> {
    pub name: String,
    pub table: &'a Table,
    pub cols: Vec<Col>,
}

pub fn plan<'a>(tables: &'a [Table], prefix: &str, mode: DualMode) -> Vec<Plan<'a>> {
    let mut seen = HashSet::new();
    tables
        .iter()
        .map(|t| {
            let mut cs = HashSet::new();
            let mut cols = vec![];
            for (i, f) in t.fields.iter().enumerate() {
                let ty = infer(&t.rows, i, mode);
                let name = unique(f, &mut cs);
                let hidden = mode == DualMode::Both
                    && matches!(ty, Ty::Text(_))
                    && t.rows.iter().any(|r| matches!(&r[i], Value::Dual(_)));
                cols.push(Col { name: name.clone(), src: i, ty });
                if hidden {
                    cols.push(Col { name: unique(&format!("{name}__num"), &mut cs), src: i, ty: Ty::Double });
                }
            }
            Plan { name: unique(&format!("{prefix}{}", t.name), &mut seen), table: t, cols }
        })
        .collect()
}

impl Dialect {
    pub fn quote(self, n: &str) -> String {
        match self {
            Dialect::Mysql => format!("`{}`", n.replace('`', "``")),
            _ => format!("\"{}\"", n.replace('"', "\"\"")),
        }
    }
    fn ty(self, t: Ty, big: bool) -> String {
        match (self, t) {
            (Dialect::Sqlite, Ty::Int) => "INTEGER".into(),
            (_, Ty::Int) => "BIGINT".into(),
            (Dialect::Mysql, Ty::Double) => "DOUBLE".into(),
            (Dialect::Postgres, Ty::Double) => "DOUBLE PRECISION".into(),
            (Dialect::Sqlite, Ty::Double) => "REAL".into(),
            (_, Ty::Date) => "DATE".into(),
            (Dialect::Mysql, Ty::DateTime { ms: true }) => "DATETIME(3)".into(),
            (Dialect::Postgres, Ty::DateTime { .. }) => "TIMESTAMP".into(),
            (_, Ty::DateTime { .. }) => "DATETIME".into(),
            (_, Ty::Time) => "TIME".into(),
            (Dialect::Mysql, Ty::Text(n)) => match n {
                0..=50 if !big => "VARCHAR(50)".into(),
                51..=255 if !big => "VARCHAR(255)".into(),
                0..=16_000 => "TEXT".into(),
                _ => "LONGTEXT".into(),
            },
            (_, Ty::Text(_)) => "TEXT".into(),
        }
    }
    pub fn create(self, p: &Plan, name: &str) -> String {
        // MySQL limits a row to 65,535 bytes: beyond that, texts become TEXT.
        let bytes: usize = p.cols.iter().map(|c| match c.ty { Ty::Text(n) => if n <= 50 { 204 } else { 1024 }, _ => 8 }).sum();
        let cols: Vec<String> =
            p.cols.iter().map(|c| format!("  {} {}", self.quote(&c.name), self.ty(c.ty, bytes > 60_000))).collect();
        let tail = match (self, &p.table.comment) {
            (Dialect::Mysql, Some(c)) => format!(" DEFAULT CHARSET=utf8mb4 COMMENT={}", self.text(&c.chars().take(2000).collect::<String>())),
            (Dialect::Mysql, None) => " DEFAULT CHARSET=utf8mb4".into(),
            _ => String::new(),
        };
        format!("CREATE TABLE {} (\n{}\n){tail}", self.quote(name), cols.join(",\n"))
    }
    fn text(self, s: &str) -> String {
        let s = s.replace('\'', "''");
        if self == Dialect::Mysql { format!("'{}'", s.replace('\\', "\\\\")) } else { format!("'{s}'") }
    }
    fn literal(self, c: &Cell) -> String {
        match c {
            Cell::Null => "NULL".into(),
            Cell::Int(i) => i.to_string(),
            Cell::Double(d) => format!("{d:?}"),
            Cell::Text(s) => self.text(s),
        }
    }
}

const BATCH: usize = 500;

fn stopped(c: &AtomicBool) -> R<()> {
    if c.load(Relaxed) { err(E_CANCEL, "Save interrupted: nothing was changed") } else { Ok(()) }
}

pub fn write_sql(path: &Path, plans: &[Plan], d: Dialect, mode: IfExists, cancel: &AtomicBool) -> R<()> {
    // Temporary file: stopping does not leave a truncated .sql in place of the old one.
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let r = dump(&part, plans, d, mode, cancel)
        .and_then(|_| std::fs::rename(&part, path).ctx(E_FILE, format!("Writing {}", path.display())));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

fn dump(path: &Path, plans: &[Plan], d: Dialect, mode: IfExists, cancel: &AtomicBool) -> R<()> {
    let f = std::fs::File::create(path).ctx(E_FILE, format!("Writing {}", path.display()))?;
    let mut w = std::io::BufWriter::new(f);
    let mut go = || -> std::io::Result<()> {
        writeln!(w, "-- Generated by loadcraft")?;
        if d == Dialect::Mysql {
            writeln!(w, "SET NAMES utf8mb4;")?;
        }
        for p in plans {
            let t = d.quote(&p.name);
            writeln!(w, "\n-- {}: {} rows", p.name.replace(['\n', '\r'], " "), p.table.rows.len())?;
            match mode {
                IfExists::Replace => writeln!(w, "DROP TABLE IF EXISTS {t};\n{};", d.create(p, &p.name))?,
                IfExists::Fail => writeln!(w, "{};", d.create(p, &p.name))?,
                IfExists::Append => {
                    writeln!(w, "{};", d.create(p, &p.name).replacen("CREATE TABLE", "CREATE TABLE IF NOT EXISTS", 1))?
                }
            }
            let cols = p.cols.iter().map(|c| d.quote(&c.name)).collect::<Vec<_>>().join(", ");
            writeln!(w, "BEGIN;")?;
            for chunk in p.table.rows.chunks(BATCH) {
                if cancel.load(Relaxed) {
                    return Ok(());
                }
                writeln!(w, "INSERT INTO {t} ({cols}) VALUES")?;
                for (i, r) in chunk.iter().enumerate() {
                    let v = p.cols.iter().map(|c| d.literal(&cell(&r[c.src], c.ty))).collect::<Vec<_>>().join(", ");
                    writeln!(w, "({v}){}", if i + 1 == chunk.len() { ";" } else { "," })?;
                }
            }
            writeln!(w, "COMMIT;")?;
        }
        w.flush()
    };
    go().ctx(E_FILE, format!("Writing {}", path.display()))?;
    stopped(cancel)
}

pub fn to_sqlite(path: &Path, plans: &[Plan], mode: IfExists, cancel: &AtomicBool) -> R<()> {
    let mut c = rusqlite::Connection::open(path).ctx(E_DB, format!("Opening {}", path.display()))?;
    // A single transaction: everything is written, or nothing.
    let tx = c.transaction().ctx(E_DB, "SQLite")?;
    let d = Dialect::Sqlite;
    for p in plans {
        let t = d.quote(&p.name);
        let what = || format!("SQLite, table {}", p.name);
        let exists: i64 = tx
            .query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND lower(name)=lower(?1)", [&p.name], |r| r.get(0))
            .ctx(E_DB, what())?;
        if exists > 0 && mode == IfExists::Fail {
            return err(E_DB, already(&p.name));
        }
        if exists > 0 && mode == IfExists::Replace {
            tx.execute_batch(&format!("DROP TABLE {t}")).ctx(E_DB, what())?;
        }
        if exists == 0 || mode == IfExists::Replace {
            tx.execute_batch(&d.create(p, &p.name)).ctx(E_DB, what())?;
        }
        let cols = p.cols.iter().map(|c| d.quote(&c.name)).collect::<Vec<_>>().join(", ");
        let marks = vec!["?"; p.cols.len()].join(", ");
        let mut q = tx.prepare(&format!("INSERT INTO {t} ({cols}) VALUES ({marks})")).ctx(E_DB, what())?;
        for (i, r) in p.table.rows.iter().enumerate() {
            if i % 4096 == 0 {
                stopped(cancel)?;
            }
            use rusqlite::types::Value as V;
            let v = p.cols.iter().map(|c| match cell(&r[c.src], c.ty) {
                Cell::Null => V::Null,
                Cell::Int(i) => V::Integer(i),
                Cell::Double(x) => V::Real(x),
                Cell::Text(s) => V::Text(s),
            });
            q.execute(rusqlite::params_from_iter(v)).ctx(E_DB, what())?;
        }
    }
    tx.commit().ctx(E_DB, "SQLite")
}

fn already(n: &str) -> String {
    format!("Table “{n}” already exists: nothing was changed. Choose to replace it or to append the rows")
}

pub fn to_mysql(url: &str, plans: &[Plan], mode: IfExists, cancel: &AtomicBool) -> R<()> {
    use mysql::prelude::Queryable;
    let mut c = crate::db::mysql_open(url)?;
    let d = Dialect::Mysql;
    let db: Option<Option<String>> = c.query_first("SELECT DATABASE()").ctx(E_DB, "MySQL")?;
    if db.flatten().is_none() {
        return err(E_NODB, "The MySQL URL must name a database: mysql://user@host:3306/database");
    }
    let names: Vec<String> = c.query("SHOW TABLES").ctx(E_DB, "MySQL")?;
    let exists = |n: &str| names.iter().any(|x| x.to_lowercase() == n.to_lowercase());
    if mode == IfExists::Fail {
        if let Some(p) = plans.iter().find(|p| exists(&p.name)) {
            return err(E_DB, already(&p.name));
        }
    }
    let max: usize = c.query_first("SELECT @@max_allowed_packet").ctx(E_DB, "MySQL")?.unwrap_or(1 << 22);
    // Strict mode: MySQL rejects a truncated value instead of silently altering it.
    c.query_drop("SET SESSION sql_mode='STRICT_ALL_TABLES,NO_ZERO_DATE,NO_ENGINE_SUBSTITUTION'").ctx(E_DB, "MySQL")?;

    // Load into temporary tables, swapped in only at the end.
    let tmp = |n: &str| format!("{}__qc", clip(n, 58));
    let direct = |p: &Plan| mode == IfExists::Append && exists(&p.name);
    let staged: Vec<&Plan> = plans.iter().filter(|p| !direct(p)).collect();
    let mut made: Vec<String> = vec![];
    let mut go = |c: &mut mysql::Conn| -> R<()> {
        for p in &staged {
            let n = tmp(&p.name);
            if exists(&n) {
                return err(E_DB, format!("Temporary table “{n}” already exists (interrupted run?). Delete it and run again"));
            }
            c.query_drop(d.create(p, &n)).ctx(E_DB, format!("MySQL, creating {}", p.name))?;
            made.push(n.clone());
        }
        c.query_drop("START TRANSACTION").ctx(E_DB, "MySQL")?;
        for p in plans {
            let n = if direct(p) { p.name.clone() } else { tmp(&p.name) };
            insert(c, p, &n, max, cancel).map_err(|e| QErr { code: e.code, msg: format!("Table {}: {}", p.name, e.msg) })?;
        }
        c.query_drop("COMMIT").ctx(E_DB, "MySQL")?;
        // RENAME TABLE is atomic: the old table stays readable until the switch.
        let mut ren = vec![];
        let mut old = vec![];
        for p in &staged {
            if exists(&p.name) {
                let o = format!("{}__old", clip(&p.name, 58));
                ren.push(format!("{} TO {}", d.quote(&p.name), d.quote(&o)));
                old.push(d.quote(&o));
            }
            ren.push(format!("{} TO {}", d.quote(&tmp(&p.name)), d.quote(&p.name)));
        }
        if !ren.is_empty() {
            c.query_drop(format!("RENAME TABLE {}", ren.join(", "))).ctx(E_DB, "MySQL, swapping tables in")?;
            made.clear();
        }
        if !old.is_empty() {
            c.query_drop(format!("DROP TABLE {}", old.join(", "))).ctx(E_DB, "MySQL, cleanup")?;
        }
        Ok(())
    };
    let r = go(&mut c);
    if r.is_err() {
        let _ = c.query_drop("ROLLBACK");
        for n in &made {
            let _ = c.query_drop(format!("DROP TABLE IF EXISTS {}", d.quote(n)));
        }
    }
    r
}

fn insert(c: &mut mysql::Conn, p: &Plan, name: &str, max: usize, cancel: &AtomicBool) -> R<()> {
    use mysql::prelude::Queryable;
    let d = Dialect::Mysql;
    let cols = p.cols.iter().map(|c| d.quote(&c.name)).collect::<Vec<_>>().join(", ");
    let head = format!("INSERT INTO {} ({cols}) VALUES ", d.quote(name));
    let limit = (max / 2).min(1 << 20);
    let mut q = head.clone();
    for r in p.table.rows.iter() {
        if q.len() > head.len() {
            q.push(',');
        }
        q.push('(');
        for (i, k) in p.cols.iter().enumerate() {
            if i > 0 {
                q.push(',');
            }
            q += &d.literal(&cell(&r[k.src], k.ty));
        }
        q.push(')');
        if q.len() > limit {
            stopped(cancel)?;
            c.query_drop(&q).ctx(E_DB, "inserting rows")?;
            q.truncate(head.len());
        }
    }
    if q.len() > head.len() {
        c.query_drop(&q).ctx(E_DB, "inserting rows")?;
    }
    Ok(())
}

// ------------------------------------------------------------------ CSV

/// File name safe on every system, case-insensitively unique.
fn file_name(table: &str, seen: &mut HashSet<String>) -> String {
    let clean: String = table.chars().map(|c| if "/\\:*?\"<>|".contains(c) || c.is_control() { '_' } else { c }).collect();
    let clean = clean.trim().trim_start_matches('.').to_string();
    unique(if clean.is_empty() { "table" } else { &clean }, seen)
}

fn csv_field(s: &str, sep: char) -> String {
    if s.contains([sep, '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

fn csv_cell(c: Cell, sep: char) -> String {
    match c {
        Cell::Null => String::new(),
        Cell::Int(i) => i.to_string(),
        Cell::Double(d) => num_text(d),
        Cell::Text(s) => csv_field(&s, sep),
    }
}

const BOM: &str = "\u{feff}";

/// CSV file settings
#[derive(Debug, Clone, PartialEq)]
pub struct Csv {
    pub dir: std::path::PathBuf,
    pub separator: char,
    /// `.csv.gz` files compressed with gzip
    pub gzip: bool,
}

/// One `<table>.csv` (or `.csv.gz`) file per table, in UTF-8 with BOM.
/// Everything is written to temporary files, renamed only once everything has succeeded.
pub fn to_csv(o: &Csv, plans: &[Plan], mode: IfExists, cancel: &AtomicBool) -> R<Vec<String>> {
    let (dir, sep) = (o.dir.as_path(), o.separator);
    let ext = if o.gzip { "csv.gz" } else { "csv" };
    if !dir.is_dir() {
        return err(E_FILE, format!("Folder {} does not exist", dir.display()));
    }
    let mut seen = HashSet::new();
    let files: Vec<_> = plans.iter().map(|p| dir.join(format!("{}.{ext}", file_name(&p.name, &mut seen)))).collect();
    if mode == IfExists::Fail {
        if let Some(f) = files.iter().find(|f| f.exists()) {
            return err(E_FILE, format!("File {} already exists: nothing was written. Choose to replace it or to append the rows", f.display()));
        }
    }
    let parts: Vec<_> = files.iter().map(|f| std::path::PathBuf::from(format!("{}.part", f.display()))).collect();
    let r = (|| -> R<()> {
        for ((p, f), part) in plans.iter().zip(&files).zip(&parts) {
            write_csv(p, f, part, sep, o.gzip, mode, cancel)?;
        }
        Ok(())
    })();
    if r.is_err() {
        parts.iter().for_each(|p| _ = std::fs::remove_file(p));
        r?;
    }
    for (part, f) in parts.iter().zip(&files) {
        std::fs::rename(part, f).ctx(E_FILE, format!("Writing {}", f.display()))?;
    }
    Ok(files.iter().map(|f| f.display().to_string()).collect())
}

fn write_csv(p: &Plan, file: &Path, part: &Path, sep: char, gzip: bool, mode: IfExists, cancel: &AtomicBool) -> R<()> {
    use std::io::Read;
    let head = p.cols.iter().map(|c| csv_field(&c.name, sep)).collect::<Vec<_>>().join(&sep.to_string());
    let append = mode == IfExists::Append && file.exists();
    if append {
        // Appended rows must match the columns already present.
        let f = std::fs::File::open(file).ctx(E_FILE, format!("Reading {}", file.display()))?;
        let mut r: Box<dyn Read> = if gzip { Box::new(flate2::read::MultiGzDecoder::new(f)) } else { Box::new(f) };
        let mut start = vec![0; 64 * 1024];
        let n = r.read(&mut start).ctx(E_FILE, format!("Reading {}", file.display()))?;
        let start = String::from_utf8_lossy(&start[..n]);
        let first = start.trim_start_matches(BOM).split(['\r', '\n']).next().unwrap_or("");
        if first != head {
            return err(E_FILE, format!("{} does not have the same columns as table “{}”: nothing was written", file.display(), p.name));
        }
        std::fs::copy(file, part).ctx(E_FILE, format!("Copying {}", file.display()))?;
    }
    let f = std::fs::OpenOptions::new().create(true).append(append).write(true).truncate(!append).open(part);
    let f = std::io::BufWriter::new(f.ctx(E_FILE, format!("Writing {}", file.display()))?);
    // When appending, gzip accepts a new compressed block at the end of the file.
    let mut w: Box<dyn Write> = if gzip { Box::new(flate2::write::GzEncoder::new(f, flate2::Compression::default())) } else { Box::new(f) };
    let mut go = || -> std::io::Result<()> {
        if !append {
            write!(w, "{BOM}{head}\r\n")?;
        }
        for (i, r) in p.table.rows.iter().enumerate() {
            if i % 4096 == 0 && cancel.load(Relaxed) {
                return Ok(());
            }
            let line = p.cols.iter().map(|c| csv_cell(cell(&r[c.src], c.ty), sep)).collect::<Vec<_>>().join(&sep.to_string());
            write!(w, "{line}\r\n")?;
        }
        w.flush()
    };
    go().ctx(E_FILE, format!("Writing {}", file.display()))?;
    // Closing the encoder writes the end of the gzip block
    drop(w);
    stopped(cancel)
}
