//! MCP (Model Context Protocol) server: agents run and study Qlik scripts.
//!
//! stdio transport: one JSON-RPC message per line on standard input and output;
//! the log goes to standard error. All file reads and writes are restricted
//! to the root folder; SQL connections are set at startup and referred to by name.
use crate::export::{Csv, Dialect, DualMode, IfExists};
use crate::job::{self, Level, Options, Report};
use crate::paths::confine;
use crate::value::*;
use clap::ValueEnum;
use serde_json::{json, Map, Value as J};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex};

/// Supported protocol versions, newest first
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// Settings fixed when the server starts, out of the agents' reach
#[derive(Debug, Clone)]
pub struct Config {
    /// Root folder: agents' paths are relative to it and cannot leave it
    pub root: PathBuf,
    /// MySQL destinations available for export: NAME → URL
    pub mysql: Vec<(String, String)>,
    /// Sources of the script's SELECTs: NAME → URL
    pub connections: Vec<(String, String)>,
    pub libs: Vec<(String, String)>,
    pub paths: Vec<(String, String)>,
    /// Maximum number of preview rows per table
    pub max_rows: usize,
}

// ------------------------------------------------------------------ Documentation

pub struct Doc {
    pub topic: &'static str,
    pub title: &'static str,
    pub text: &'static str,
}

pub const DOCS: [Doc; 5] = [
    Doc { topic: "guide", title: "Agent guide: workflow, tools, paths, limits", text: include_str!("../docs/mcp/guide.md") },
    Doc { topic: "syntax", title: "Script syntax: statements, prefixes, variables, file formats", text: include_str!("../docs/mcp/syntax.md") },
    Doc { topic: "functions", title: "All script functions, by family", text: include_str!("../docs/mcp/functions.md") },
    Doc { topic: "export", title: "SQL and CSV export: types, dual values, existing tables", text: include_str!("../docs/mcp/export.md") },
    Doc { topic: "errors", title: "Error messages, unsupported cases and differences from Qlik", text: include_str!("../docs/mcp/errors.md") },
];

pub const EXAMPLES: [(&str, &str); 8] = [
    ("sales", include_str!("../examples/sales.qvs")),
    ("calendar", include_str!("../examples/calendar.qvs")),
    ("budget", include_str!("../examples/budget.qvs")),
    ("hierarchy", include_str!("../examples/hierarchy.qvs")),
    ("intervals", include_str!("../examples/intervals.qvs")),
    ("incremental", include_str!("../examples/incremental.qvs")),
    ("cleaning", include_str!("../examples/cleaning.qvs")),
    ("common", include_str!("../examples/common.qvs")),
];

fn example_title(text: &str) -> &str {
    text.lines().next().unwrap_or("").trim_start_matches('/').trim()
}

/// Sections (## or ### heading) containing every search word, ignoring case and accents.
fn search(query: &str) -> Vec<(String, String)> {
    let words: Vec<String> = fold(query).split_whitespace().map(String::from).collect();
    let mut hits = vec![];
    for d in &DOCS {
        let mut sections: Vec<(String, String)> = vec![];
        for line in d.text.lines() {
            if line.starts_with("## ") || line.starts_with("### ") || sections.is_empty() {
                sections.push((line.trim_start_matches('#').trim().to_string(), String::new()));
            }
            let s = sections.last_mut().unwrap();
            s.1.push_str(line);
            s.1.push('\n');
        }
        for (title, body) in sections {
            let (t, b) = (fold(&title), fold(&body));
            if words.iter().all(|w| b.contains(w.as_str())) {
                // Sections whose title matches come first.
                let score = words.iter().filter(|w| t.contains(w.as_str())).count();
                hits.push((score, format!("{} › {title}", d.topic), body));
            }
        }
    }
    hits.sort_by(|a, b| b.0.cmp(&a.0));
    hits.into_iter().map(|h| (h.1, h.2)).collect()
}

fn fold(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

const INSTRUCTIONS: &str = "loadcraft runs Qlik load scripts (QlikView, Qlik Sense) without Qlik: \
it reads the files (CSV, Excel, QVD…), applies the script and saves the resulting tables to SQL (MySQL/MariaDB, \
SQLite, .sql file) or CSV. Recommended workflow: get_documentation (topic “guide”) the first time, \
list_files and inspect_file to discover the data, check_script then run_script without a destination to see \
the tables, and finally run_script with a destination; save_script saves a script you wrote or corrected. Paths are relative to the server's root folder and \
cannot leave it. For a function or a statement, use get_documentation with “query”.";

// ------------------------------------------------------------------ Tools

fn tools(cfg: &Config) -> J {
    let mysql_names: Vec<&str> = cfg.mysql.iter().map(|m| m.0.as_str()).collect();
    let script_props = json!({
        "script": { "type": "string", "description": "Text of the Qlik script. Takes precedence over “path”; “path” is then only used as the base folder for relative paths." },
        "path": { "type": "string", "description": "Path of a .qvs script, relative to the root folder. Paths in the script (FROM, Include, STORE) start from its folder." }
    });
    let topics: Vec<&str> = DOCS.iter().map(|d| d.topic).collect();
    let mut run_props = script_props.as_object().unwrap().clone();
    let extra = json!({
        "preview_rows": { "type": "integer", "minimum": 0, "maximum": cfg.max_rows, "default": 20, "description": "Rows returned per table for the preview." },
        "tables": { "type": "array", "items": { "type": "string" }, "description": "Keep only these tables (preview and export). All by default." },
        "variables": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Variables set before the script, like SET NAME=value. E.g. {\"vYear\": \"2024\"}." },
        "libs": { "type": "object", "additionalProperties": { "type": "string" }, "description": "lib:// connections: NAME → folder relative to the root. E.g. {\"DataFiles\": \"data\"}." },
        "path_map": { "type": "object", "additionalProperties": { "type": "string" }, "description": "Windows path prefixes to replace: prefix → relative folder. E.g. {\"C:\\\\Qlik\\\\Data\": \"data\"}." },
        "destination": {
            "type": "object",
            "description": "Where to save the tables. Without a destination: preview only, nothing is written (except by STORE in the script).",
            "properties": {
                "type": { "type": "string", "enum": ["none", "sqlite", "sql", "csv", "mysql"], "description": "none: preview; sqlite: SQLite database; sql: SQL script file; csv: one CSV file per table; mysql: MySQL/MariaDB server declared at startup." },
                "path": { "type": "string", "description": "sqlite: .db file; sql: .sql file; csv: folder (created if missing). Relative to the root." },
                "dialect": { "type": "string", "enum": ["mysql", "postgres", "sqlite"], "default": "mysql", "description": "Dialect of the .sql file." },
                "separator": { "type": "string", "default": ";", "description": "CSV separator: one character, or “tab”." },
                "gzip": { "type": "boolean", "default": false, "description": "CSV files compressed as .csv.gz." },
                "connection": { "type": "string", "enum": mysql_names, "description": "Name of a MySQL destination declared when the server started." }
            },
            "required": ["type"]
        },
        "if_exists": { "type": "string", "enum": ["fail", "replace", "append"], "default": "fail", "description": "If a table (or a CSV file) already exists: refuse without changing anything, replace it, or append the rows." },
        "dual": { "type": "string", "enum": ["auto", "text", "num", "both"], "default": "auto", "description": "Dual values (1 and “Jan”): auto = number if the displayed form is a number, otherwise the text; text; num; both = auto plus a <field>__num column." },
        "table_prefix": { "type": "string", "description": "Prefix added to the names of the saved tables." }
    });
    run_props.extend(extra.as_object().unwrap().clone());
    json!([
        {
            "name": "check_script",
            "title": "Check a Qlik script",
            "description": "Parses a script's syntax without running it or reading any data: unknown statements, parentheses, non-existent functions, badly closed IF/FOR/SUB blocks. Statements containing $(…) are only checked at run time. Returns the list of problems with their line numbers.",
            "inputSchema": { "type": "object", "properties": script_props },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "run_script",
            "title": "Run a Qlik script",
            "description": "Runs a Qlik load script and returns, for each resulting table, its columns with their SQL type, its row count and a preview; plus the log (TRACE, warnings, ignored errors). With “destination”, also saves the tables (SQLite, .sql file, CSV, MySQL). Without a destination nothing is saved, but STORE statements in the script do write their files. On error, the message gives the script line at fault. A run can be cancelled with notifications/cancelled.",
            "inputSchema": { "type": "object", "properties": run_props },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
        },
        {
            "name": "save_script",
            "title": "Save a script",
            "description": "Writes a Qlik script to a .qvs file in the root folder (folders are created as needed). Refuses to replace an existing file unless “overwrite” is set. The script is not run: call check_script or run_script first.",
            "inputSchema": { "type": "object", "properties": {
                "path": { "type": "string", "description": ".qvs file relative to the root." },
                "script": { "type": "string", "description": "Text of the script." },
                "overwrite": { "type": "boolean", "default": false, "description": "Replace the file if it exists." }
            }, "required": ["path", "script"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "get_documentation",
            "title": "loadcraft documentation",
            "description": "Complete documentation of the script language as loadcraft understands it. Without arguments: table of contents. “topic” returns a whole chapter; “query” finds the sections containing all the words (e.g. “applymap”, “crosstable”, “date format”, “if_exists”).",
            "inputSchema": { "type": "object", "properties": {
                "topic": { "type": "string", "enum": topics, "description": "Chapter to read in full." },
                "query": { "type": "string", "description": "Words to search for in the whole documentation, ignoring case and accents." }
            }},
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "get_example",
            "title": "Example scripts",
            "description": "Commented example Qlik scripts (calendar, CROSSTABLE, HIERARCHY, INTERVALMATCH, incremental QVD load, data cleaning…). Without “name”: the list; with “name”: the text of the script.",
            "inputSchema": { "type": "object", "properties": {
                "name": { "type": "string", "enum": EXAMPLES.iter().map(|e| e.0).collect::<Vec<_>>() }
            }},
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "list_files",
            "title": "List files",
            "description": "Lists the files and folders of the root folder (or of a subfolder), with their size. Hidden files are omitted.",
            "inputSchema": { "type": "object", "properties": {
                "dir": { "type": "string", "description": "Subfolder relative to the root. Root by default." },
                "pattern": { "type": "string", "description": "Name filter with * and ? wildcards, e.g. “*.qvd”." },
                "recursive": { "type": "boolean", "default": false, "description": "Also walk the subfolders (2000 entries at most)." }
            }},
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "inspect_file",
            "title": "Inspect a data file",
            "description": "Shows what you need to know to write the LOAD of a file: QVD → table name, fields, row count; Excel → sheets and first rows; text (CSV, TXT…) → encoding, likely separator and raw first lines.",
            "inputSchema": { "type": "object", "properties": {
                "path": { "type": "string", "description": "File relative to the root." },
                "lines": { "type": "integer", "minimum": 1, "maximum": 200, "default": 10, "description": "Number of lines to show." }
            }, "required": ["path"] },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }
    ])
}

type Out = Result<(String, Option<J>), String>;

fn s<'a>(a: &'a Map<String, J>, k: &str) -> Option<&'a str> {
    a.get(k).and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty())
}

fn pairs(a: &Map<String, J>, k: &str) -> Result<Vec<(String, String)>, String> {
    match a.get(k) {
        None | Some(J::Null) => Ok(vec![]),
        Some(J::Object(m)) => Ok(m
            .iter()
            .map(|(n, v)| (n.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string())))
            .collect()),
        _ => Err(format!("“{k}” must be a NAME → value object")),
    }
}

impl Config {
    /// Path given by an agent → real path, refused if it leaves the root
    fn path(&self, raw: &str) -> Result<PathBuf, String> {
        let p = self.root.join(raw.trim());
        confine(Some(&self.root), &p, raw).map_err(|e| e.msg)?;
        Ok(p)
    }

    fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).map_or_else(|_| p.display().to_string(), |r| r.display().to_string())
    }

    /// Script text and location used as the base of relative paths
    fn script(&self, a: &Map<String, J>) -> Result<(String, PathBuf), String> {
        match (s(a, "script"), s(a, "path")) {
            (Some(t), p) => Ok((t.to_string(), p.map_or(Ok(self.root.join("script.qvs")), |p| self.path(p))?)),
            (None, Some(p)) => {
                let p = self.path(p)?;
                Ok((job::read_script(&p).map_err(|e| e.msg)?.0, p))
            }
            (None, None) => Err("Provide “script” (the text) or “path” (a .qvs file)".into()),
        }
    }
}

fn check_script(cfg: &Config, a: &Map<String, J>) -> Out {
    let (text, _) = cfg.script(a)?;
    let problems = job::check(&text).unwrap_or_else(|e| vec![e.msg]);
    let txt = if problems.is_empty() {
        "No problems found. Statements containing $(…) are only checked at run time.".to_string()
    } else {
        format!("{} problem(s):\n\n{}", problems.len(), problems.iter().map(|p| format!("- {}", p.replace('\n', "\n  "))).collect::<Vec<_>>().join("\n"))
    };
    Ok((txt, Some(json!({ "ok": problems.is_empty(), "problems": problems }))))
}

fn options(cfg: &Config, a: &Map<String, J>) -> Result<Options, String> {
    let (text, path) = cfg.script(a)?;
    let mut o = Options::new(text, path);
    o.root = Some(cfg.root.clone());
    o.connections = cfg.connections.clone();
    let rel = |l: Vec<(String, String)>| -> Result<Vec<(String, String)>, String> {
        l.into_iter().map(|(n, d)| Ok((n, cfg.root.join(d).display().to_string()))).collect()
    };
    o.libs = cfg.libs.iter().cloned().chain(rel(pairs(a, "libs")?)?).collect();
    o.paths = cfg.paths.iter().cloned().chain(rel(pairs(a, "path_map")?)?).collect();
    o.vars = pairs(a, "variables")?;
    o.preview = a.get("preview_rows").and_then(|v| v.as_u64()).map_or(20, |n| n as usize).min(cfg.max_rows);
    o.tables = match a.get("tables") {
        Some(J::Array(l)) => l.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        _ => vec![],
    };
    let pick = |k: &str| s(a, k).map(String::from);
    if let Some(v) = pick("if_exists") {
        o.if_exists = IfExists::from_str(&v, true).map_err(|_| format!("Unknown if_exists: {v}"))?;
    }
    if let Some(v) = pick("dual") {
        o.dual = DualMode::from_str(&v, true).map_err(|_| format!("Unknown dual: {v}"))?;
    }
    o.table_prefix = pick("table_prefix").unwrap_or_default();
    let Some(J::Object(d)) = a.get("destination") else { return Ok(o) };
    let need = |k: &str| s(d, k).ok_or(format!("destination: “{k}” is required for this type"));
    match s(d, "type").unwrap_or("none") {
        "none" => {}
        "sqlite" => o.sqlite = Some(cfg.path(need("path")?)?),
        "sql" => {
            let dialect = s(d, "dialect").unwrap_or("mysql");
            let dialect = Dialect::from_str(dialect, true).map_err(|_| format!("Unknown dialect: {dialect}"))?;
            o.sql = Some((cfg.path(need("path")?)?, dialect));
        }
        "csv" => {
            let sep = match s(d, "separator").unwrap_or(";") {
                "tab" | "\t" => '\t',
                x if x.chars().count() == 1 && !matches!(x, "\"" | "\n" | "\r") => x.chars().next().unwrap(),
                x => return Err(format!("Invalid CSV separator: “{x}” (one character, or “tab”)")),
            };
            let gzip = d.get("gzip").and_then(|v| v.as_bool()).unwrap_or(false);
            o.csv = Some(Csv { dir: cfg.path(need("path")?)?, separator: sep, gzip });
        }
        "mysql" => {
            let name = need("connection")?;
            let url = cfg.mysql.iter().find(|m| m.0.eq_ignore_ascii_case(name)).map(|m| m.1.clone());
            o.mysql = Some(url.ok_or_else(|| {
                let known: Vec<&str> = cfg.mysql.iter().map(|m| m.0.as_str()).collect();
                if known.is_empty() {
                    "No MySQL destination: the server must be started with --mysql NAME=mysql://…".to_string()
                } else {
                    format!("Unknown MySQL destination: {name} (available: {})", known.join(", "))
                }
            })?);
        }
        t => return Err(format!("Unknown destination type: {t}")),
    }
    // The folder of a database or .sql file is created if missing, like the CSV folder.
    for f in [o.sqlite.as_ref(), o.sql.as_ref().map(|s| &s.0)].into_iter().flatten() {
        if let Some(d) = f.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("Creating folder {}: {e}", cfg.rel(d)))?;
        }
    }
    Ok(o)
}

fn md_cell(s: &str) -> String {
    let s: String = s.chars().take(120).collect();
    s.replace('|', "\\|").replace(['\n', '\r'], " ")
}

fn run_script(cfg: &Config, a: &Map<String, J>, cancel: Arc<AtomicBool>) -> Out {
    let o = options(cfg, a)?;
    let lines: Arc<Mutex<Vec<(Level, String)>>> = Default::default();
    let sink = lines.clone();
    let log = Arc::new(move |l: Level, s: &str| sink.lock().unwrap().push((l, s.trim().to_string())));
    let r = job::run(&o, log, cancel.clone());
    let lines = std::mem::take(&mut *lines.lock().unwrap());
    let level = |l: Level| match l {
        Level::Info => "info",
        Level::Warn => "warning",
        Level::Error => "error",
    };
    // The last 300 log lines are enough to understand what happened.
    let skip = lines.len().saturating_sub(300);
    let entries: Vec<J> = lines[skip..].iter().map(|(l, m)| json!({ "level": level(*l), "message": m })).collect();
    let log_txt = lines[skip..]
        .iter()
        .map(|(l, m)| if *l == Level::Info { m.clone() } else { format!("[{}] {m}", level(*l)) })
        .collect::<Vec<_>>()
        .join("\n");
    let log_txt = if skip > 0 { format!("({skip} older lines omitted)\n{log_txt}") } else { log_txt };
    match r {
        Err(e) => {
            let what = if cancel.load(Relaxed) { "Run cancelled" } else { "The script failed, nothing was saved" };
            Err(format!("{what}.\n\n{}\n\n### Log\n```\n{log_txt}\n```", e.msg))
        }
        // A failed save is an error for the agent, with the tables to help it understand.
        Ok(rep) if rep.saved.is_err() => Err(report(cfg, rep, entries, &log_txt).0),
        Ok(rep) => Ok(report(cfg, rep, entries, &log_txt)),
    }
}

fn report(cfg: &Config, r: Report, entries: Vec<J>, log_txt: &str) -> (String, Option<J>) {
    let mut t = format!(
        "Script run: {} table(s), {} row(s), {} error(s) ignored by ErrorMode=0.\n",
        r.tables.len(),
        r.rows(),
        r.errors
    );
    let saved = match &r.saved {
        Ok(l) if l.is_empty() => {
            t += "No destination: nothing was saved.\n";
            json!({ "ok": true, "done": [] })
        }
        Ok(l) => {
            t += &l.iter().map(|x| format!("Saved: {}\n", x.replace(&format!("{}/", cfg.root.display()), ""))).collect::<String>();
            json!({ "ok": true, "done": l })
        }
        Err(e) => {
            t += &format!("**Saving failed**: {}\n", e.msg);
            json!({ "ok": false, "error": e.msg })
        }
    };
    let mut tables = vec![];
    for p in &r.tables {
        t += &format!("\n### {} — {} row(s)\n\n", p.name, p.total);
        t += &format!("Columns: {}\n\n", p.columns.iter().map(|c| format!("{} ({})", c.name, c.ty)).collect::<Vec<_>>().join(", "));
        if !p.rows.is_empty() {
            t += &format!("| {} |\n|{}\n", p.columns.iter().map(|c| md_cell(&c.name)).collect::<Vec<_>>().join(" | "), " --- |".repeat(p.columns.len()));
            for row in &p.rows {
                t += &format!("| {} |\n", row.iter().map(|c| c.as_deref().map_or("NULL".into(), md_cell)).collect::<Vec<_>>().join(" | "));
            }
            if p.total > p.rows.len() {
                let n = p.rows.len();
                t += &format!("\n(first {n} row{s} of {})\n", p.total, s = if n > 1 { "s" } else { "" });
            }
        }
        tables.push(json!({
            "name": p.name,
            "rows": p.total,
            "columns": p.columns.iter().map(|c| json!({ "name": c.name, "type": c.ty })).collect::<Vec<_>>(),
            "preview": p.rows,
        }));
    }
    if !log_txt.is_empty() {
        t += &format!("\n### Log\n```\n{log_txt}\n```\n");
    }
    (t, Some(json!({ "tables": tables, "ignored_errors": r.errors, "saved": saved, "log": entries })))
}

fn save_script(cfg: &Config, a: &Map<String, J>) -> Out {
    let raw = s(a, "path").ok_or("“path” is required")?;
    let text = a.get("script").and_then(|v| v.as_str()).ok_or("“script” is required")?;
    if !raw.to_lowercase().ends_with(".qvs") {
        return Err("Only .qvs files can be written".into());
    }
    let p = cfg.path(raw)?;
    let overwrite = a.get("overwrite").and_then(|v| v.as_bool()).unwrap_or(false);
    if p.exists() && !overwrite {
        return Err(format!("{raw} already exists: nothing was written. Set “overwrite” to true to replace it, with the user's consent."));
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("Creating the folder: {e}"))?;
    }
    job::write_script(&p, text, false).map_err(|e| e.msg)?;
    Ok((format!("Script saved: {raw} ({} lines)", text.lines().count()), Some(json!({ "path": raw }))))
}

fn get_documentation(a: &Map<String, J>) -> Out {
    if let Some(q) = s(a, "query") {
        let hits = search(q);
        if hits.is_empty() {
            let topics: Vec<&str> = DOCS.iter().map(|d| d.topic).collect();
            return Ok((format!("Nothing found for “{q}”. Try a single word, or read a chapter: {}.", topics.join(", ")), None));
        }
        let n = hits.len();
        let mut t = format!("{n} section(s) for “{q}”{}\n", if n > 8 { "; the 8 most relevant:" } else { ":" });
        for (title, body) in hits.into_iter().take(8) {
            t += &format!("\n---\n**{title}**\n\n{body}");
        }
        return Ok((t, None));
    }
    if let Some(topic) = s(a, "topic") {
        return DOCS.iter().find(|d| d.topic == topic).map(|d| (d.text.to_string(), None)).ok_or(format!("Unknown chapter: {topic}"));
    }
    let mut t = String::from("# loadcraft documentation\n\nChapters (get_documentation with “topic”):\n\n");
    for d in &DOCS {
        t += &format!("- **{}**: {}\n", d.topic, d.title);
    }
    t += "\nSearch: get_documentation with “query”, for example “peek”, “crosstable”, “codepage”.\n";
    t += "The same texts are available as MCP resources: loadcraft://docs/<chapter>.\n";
    Ok((t, None))
}

fn get_example(a: &Map<String, J>) -> Out {
    match s(a, "name") {
        Some(n) => EXAMPLES
            .iter()
            .find(|e| e.0 == n)
            .map(|e| (format!("```qlik\n{}\n```\nThe examples' data files (data/…) are in the examples/ folder of the loadcraft project.", e.1), None))
            .ok_or(format!("Unknown example: {n}")),
        None => Ok((
            EXAMPLES.iter().map(|e| format!("- **{}**: {}\n", e.0, example_title(e.1))).collect::<String>()
                + "\nText of an example: get_example with “name”.",
            None,
        )),
    }
}

fn list_files(cfg: &Config, a: &Map<String, J>) -> Out {
    let dir = cfg.path(s(a, "dir").unwrap_or("."))?;
    if !dir.is_dir() {
        return Err(format!("Folder not found: {}", s(a, "dir").unwrap_or(".")));
    }
    let pattern = s(a, "pattern").map(|p| p.to_lowercase());
    let recursive = a.get("recursive").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut out = vec![];
    let mut todo = vec![dir];
    let mut truncated = false;
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut entries: Vec<_> = rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let p = e.path();
            // A link pointing outside is neither listed nor followed.
            if !crate::paths::inside(&cfg.root, &p) {
                continue;
            }
            let is_dir = p.is_dir();
            if is_dir && recursive {
                todo.push(p.clone());
            }
            let name = e.file_name().to_string_lossy().to_lowercase();
            if pattern.as_ref().is_some_and(|m| !crate::eval::wild(&name, m)) {
                continue;
            }
            if out.len() >= 2000 {
                truncated = true;
                break;
            }
            let size = if is_dir { None } else { e.metadata().ok().map(|m| m.len()) };
            out.push((cfg.rel(&p), is_dir, size));
        }
    }
    out.sort();
    let mut t = out
        .iter()
        .map(|(n, d, sz)| if *d { format!("{n}/\n") } else { format!("{n}  ({})\n", human(sz.unwrap_or(0))) })
        .collect::<String>();
    if out.is_empty() {
        t = "No files.\n".into();
    }
    if truncated {
        t += "(list truncated to 2000 entries: narrow it with “dir” or “pattern”)\n";
    }
    let items: Vec<J> = out.iter().map(|(n, d, sz)| json!({ "path": n, "dir": d, "size": sz })).collect();
    Ok((t, Some(json!({ "entries": items, "truncated": truncated }))))
}

fn human(n: u64) -> String {
    match n {
        n if n < 1024 => format!("{n} B"),
        n if n < 1 << 20 => format!("{:.1} KB", n as f64 / 1024.0),
        n if n < 1 << 30 => format!("{:.1} MB", n as f64 / 1048576.0),
        n => format!("{:.1} GB", n as f64 / 1073741824.0),
    }
}

fn inspect_file(cfg: &Config, a: &Map<String, J>) -> Out {
    let raw = s(a, "path").ok_or("“path” is required")?;
    let p = cfg.path(raw)?;
    if !p.is_file() {
        return Err(format!("File not found: {raw}"));
    }
    let n = a.get("lines").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 200) as usize;
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
    match ext.as_str() {
        "qvd" => {
            let h = crate::qvd::read_header(&p).map_err(|e| e.msg)?;
            let fields: Vec<&str> = h.fields.iter().map(|f| f.name.as_str()).collect();
            let t = format!(
                "QVD {raw} ({})\nTable: {}\nCreated: {}\nRows: {}\nFields ({}): {}\n\nTo load: LOAD * FROM [{raw}] (qvd);",
                human(size),
                h.table,
                h.created,
                h.records,
                fields.len(),
                fields.join(", ")
            );
            Ok((t, Some(json!({ "kind": "qvd", "table": h.table, "created": h.created, "rows": h.records, "fields": fields }))))
        }
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" => {
            use calamine::{open_workbook_auto, Reader};
            let mut wb = open_workbook_auto(&p).map_err(|e| format!("Unreadable workbook: {e}"))?;
            let mut t = format!("Workbook {raw} ({})\n", human(size));
            let mut sheets = vec![];
            for name in wb.sheet_names().to_vec() {
                let Ok(range) = wb.worksheet_range(&name) else { continue };
                let (h, w) = range.get_size();
                t += &format!("\n### Sheet “{name}”: {h} row(s), {w} column(s)\n");
                let rows: Vec<Vec<String>> = range.rows().take(n).map(|r| r.iter().map(|c| c.to_string()).collect()).collect();
                for r in &rows {
                    t += &format!("| {} |\n", r.iter().map(|c| md_cell(c)).collect::<Vec<_>>().join(" | "));
                }
                sheets.push(json!({ "name": name, "rows": h, "columns": w, "first_rows": rows }));
            }
            t += &format!("\nTo load: LOAD * FROM [{raw}] (ooxml, embedded labels, table is [SheetName]);");
            Ok((t, Some(json!({ "kind": "excel", "sheets": sheets }))))
        }
        _ => {
            use std::io::Read;
            let mut b = vec![0; 256 * 1024];
            let got = std::fs::File::open(&p).and_then(|mut f| f.read(&mut b)).map_err(|e| e.to_string())?;
            b.truncate(got);
            if b.contains(&0) && !b.starts_with(&[0xFF, 0xFE]) && !b.starts_with(&[0xFE, 0xFF]) {
                return Ok((format!("{raw} ({}) looks binary: it is not a text file that LOAD … (txt) can read.", human(size)), None));
            }
            let (enc, opt) = if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
                ("UTF-8 with BOM", "utf8")
            } else if b.starts_with(&[0xFF, 0xFE]) || b.starts_with(&[0xFE, 0xFF]) {
                ("UTF-16", "unicode")
            } else if std::str::from_utf8(&b[..b.len().saturating_sub(4)]).is_ok() {
                ("UTF-8", "utf8")
            } else {
                ("probably Windows-1252 (ANSI)", "codepage is 1252")
            };
            let text = crate::files::decode(&b, None).map_err(|e| e.msg)?;
            let lines: Vec<&str> = text.lines().take(n).collect();
            let first = lines.first().copied().unwrap_or("");
            let sep = [(';', "';'"), (',', "','"), ('\t', "'\\t'"), ('|', "'|'")]
                .into_iter()
                .map(|(c, q)| (first.matches(c).count(), q))
                .max()
                .filter(|x| x.0 > 0)
                .map(|x| x.1);
            let mut t = format!("Text file {raw} ({})\nEncoding: {enc}\n", human(size));
            if let Some(q) = sep {
                t += &format!("Likely separator: {q}\n");
            }
            t += &format!("\nFirst lines:\n```\n{}\n```\n", lines.join("\n"));
            let delim = sep.map_or(String::new(), |q| format!(", delimiter is {q}"));
            t += &format!("\nLikely load: LOAD * FROM [{raw}] (txt, {opt}, embedded labels{delim}, msq);");
            Ok((t, Some(json!({ "kind": "text", "encoding": enc, "separator": sep, "lines": lines }))))
        }
    }
}

// ------------------------------------------------------------------ Resources and prompts

fn resources() -> J {
    let mut l: Vec<J> = DOCS
        .iter()
        .map(|d| json!({ "uri": format!("loadcraft://docs/{}", d.topic), "name": d.topic, "title": d.title, "mimeType": "text/markdown", "size": d.text.len() }))
        .collect();
    l.extend(EXAMPLES.iter().map(|e| {
        json!({ "uri": format!("loadcraft://examples/{}", e.0), "name": format!("example-{}", e.0), "title": example_title(e.1), "mimeType": "text/plain", "size": e.1.len() })
    }));
    J::Array(l)
}

fn read_resource(uri: &str) -> Option<J> {
    let (mime, text) = if let Some(t) = uri.strip_prefix("loadcraft://docs/") {
        ("text/markdown", DOCS.iter().find(|d| d.topic == t)?.text)
    } else {
        ("text/plain", EXAMPLES.iter().find(|e| Some(e.0) == uri.strip_prefix("loadcraft://examples/"))?.1)
    };
    Some(json!({ "contents": [{ "uri": uri, "mimeType": mime, "text": text }] }))
}

fn prompts() -> J {
    json!([
        {
            "name": "migrate_script",
            "title": "Migrate a Qlik script to SQL",
            "description": "Analyses a script, checks that it runs and prepares the export of its tables.",
            "arguments": [
                { "name": "path", "description": ".qvs script relative to the root folder", "required": true },
                { "name": "destination", "description": "sqlite, sql, csv or mysql (optional)", "required": false }
            ]
        },
        {
            "name": "explain_script",
            "title": "Explain a Qlik script",
            "description": "Describes what a script does: sources, transformations, tables produced.",
            "arguments": [{ "name": "path", "description": ".qvs script relative to the root folder", "required": true }]
        }
    ])
}

fn get_prompt(name: &str, args: &Map<String, J>) -> Result<J, String> {
    let path = s(args, "path").ok_or("The “path” argument is required")?;
    let text = match name {
        "migrate_script" => {
            let dest = s(args, "destination").unwrap_or("to be chosen with me");
            format!(
                "Migrate the Qlik script “{path}” to SQL with the loadcraft tools.\n\
                 1. Read the guide (get_documentation, topic “guide”) if you have not already.\n\
                 2. Run check_script on “{path}”, then run_script without a destination and with preview_rows 5.\n\
                 3. If an error occurs, explain its cause (inspect_file and list_files help with source files) \
                 and suggest a fix to the script; do not change anything without my consent.\n\
                 4. Summarise the resulting tables: columns, SQL types, row counts, warnings in the log.\n\
                 5. Destination: {dest}. Before saving, remind me what will be written and where, and wait for my consent."
            )
        }
        "explain_script" => format!(
            "Explain the Qlik script “{path}” using the loadcraft tools: read it (run_script is not needed to \
             start with; check_script reports problems), then describe its data sources, its variables, its \
             transformations in order, and the tables it produces. Use get_documentation with “query” for \
             any statement or function you are not sure about. End with any risks or oddities you noticed."
        ),
        _ => return Err(format!("Unknown prompt: {name}")),
    };
    Ok(json!({ "messages": [{ "role": "user", "content": { "type": "text", "text": text } }] }))
}

// ------------------------------------------------------------------ JSON-RPC loop

type Shared = Arc<Mutex<std::io::Stdout>>;

/// Time left to current runs once the input is closed; MCP clients usually kill the server after 2 s
const CLOSING_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

fn send(out: &Shared, msg: J) {
    let mut o = out.lock().unwrap();
    let _ = writeln!(o, "{msg}");
    let _ = o.flush();
}

fn reply(out: &Shared, id: &J, result: Result<J, (i64, String)>) {
    send(
        out,
        match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
        },
    );
}

fn tool_result(r: Out) -> J {
    match r {
        Ok((text, structured)) => {
            let mut v = json!({ "content": [{ "type": "text", "text": text }], "isError": false });
            if let Some(st) = structured {
                v["structuredContent"] = st;
            }
            v
        }
        // A tool error is a normal response: the agent can read it and correct itself.
        Err(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": true }),
    }
}

/// Serves requests from standard input until it is closed.
pub fn serve(cfg: Config) -> R<()> {
    let root = cfg.root.canonicalize().ctx(E_FILE, format!("Root folder {}", cfg.root.display()))?;
    let cfg = Arc::new(Config { root, ..cfg });
    eprintln!("loadcraft MCP: root folder {}", cfg.root.display());
    let out: Shared = Arc::new(Mutex::new(std::io::stdout()));
    let running: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Default::default();
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let mut workers = vec![];
    for line in rx {
        if line.trim().is_empty() {
            continue;
        }
        let msg: J = match serde_json::from_str(&line) {
            Ok(m) => m,
            Err(e) => {
                send(&out, json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("Invalid JSON: {e}") } }));
                continue;
            }
        };
        // Batches (arrays) are no longer allowed since version 2025-06-18; each item is processed.
        let batch = match msg {
            J::Array(l) => l,
            m => vec![m],
        };
        for m in batch {
            if let Some(h) = handle(&cfg, &out, &running, m) {
                workers.push(h);
            }
        }
        workers.retain(|h| !h.is_finished());
    }
    // Input closed: short runs finish and reply; the others are stopped, so that a client that
    // has gone away does not leave a long run (and its temporary tables) behind.
    let deadline = std::time::Instant::now() + CLOSING_GRACE;
    while workers.iter().any(|h| !h.is_finished()) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for (_, c) in running.lock().unwrap().iter() {
        c.store(true, Relaxed);
    }
    for h in workers {
        let _ = h.join();
    }
    Ok(())
}

fn handle(cfg: &Arc<Config>, out: &Shared, running: &Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>, m: J) -> Option<std::thread::JoinHandle<()>> {
    let method = m.get("method").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let params = m.get("params").and_then(|p| p.as_object()).cloned().unwrap_or_default();
    let Some(id) = m.get("id").cloned() else {
        // Notification: no response.
        if method == "notifications/cancelled" {
            if let Some(c) = params.get("requestId").and_then(|r| running.lock().unwrap().remove(&r.to_string())) {
                c.store(true, Relaxed);
            }
        }
        return None;
    };
    let r: Result<J, (i64, String)> = match method.as_str() {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(VERSIONS[0]);
            let version = VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false }, "resources": { "listChanged": false, "subscribe": false }, "prompts": { "listChanged": false } },
                "serverInfo": { "name": "loadcraft", "title": "Loadcraft — Qlik scripts to SQL", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools(cfg) })),
        "resources/list" => Ok(json!({ "resources": resources() })),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [] })),
        "resources/read" => {
            let uri = params.get("uri").and_then(|v| v.as_str()).unwrap_or("");
            read_resource(uri).ok_or((-32002, format!("Resource not found: {uri}")))
        }
        "prompts/list" => Ok(json!({ "prompts": prompts() })),
        "prompts/get" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            get_prompt(name, &args).map_err(|e| (-32602, e))
        }
        "logging/setLevel" => Ok(json!({})),
        "tools/call" => {
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let args = params.get("arguments").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            if name == "run_script" {
                // Run in a separate thread: the loop stays free for cancellations.
                let cancel = Arc::new(AtomicBool::new(false));
                let key = id.to_string();
                running.lock().unwrap().insert(key.clone(), cancel.clone());
                let (cfg, out, running) = (cfg.clone(), out.clone(), running.clone());
                let h = std::thread::Builder::new().name("loadcraft-run".into()).stack_size(64 << 20).spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_script(&cfg, &args, cancel.clone())))
                        .unwrap_or_else(|_| Err("Internal loadcraft error during the run".into()));
                    // A request cancelled by the client is no longer listed and gets no response (MCP specification).
                    let listed = running.lock().unwrap().remove(&key).is_some();
                    if listed {
                        reply(&out, &id, Ok(tool_result(r)));
                    }
                });
                return h.ok();
            }
            let r = match name.as_str() {
                "check_script" => check_script(cfg, &args),
                "save_script" => save_script(cfg, &args),
                "get_documentation" => get_documentation(&args),
                "get_example" => get_example(&args),
                "list_files" => list_files(cfg, &args),
                "inspect_file" => inspect_file(cfg, &args),
                _ => {
                    reply(out, &id, Err((-32602, format!("Unknown tool: {name}"))));
                    return None;
                }
            };
            Ok(tool_result(r))
        }
        _ => Err((-32601, format!("Unsupported method: {method}"))),
    };
    reply(out, &id, r);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_examples_embedded() {
        // Every script in the examples/ folder is embedded in the server.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
        let mut on_disk: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".qvs").map(String::from))
            .collect();
        on_disk.sort();
        let mut known: Vec<String> = EXAMPLES.iter().map(|e| e.0.to_string()).collect();
        known.sort();
        assert_eq!(on_disk, known);
    }

    /// Every engine function is documented.
    #[test]
    fn functions_documented() {
        let doc = DOCS.iter().map(|d| d.text.to_lowercase()).collect::<String>();
        let names = include_str!("funcs.rs").split("const KNOWN: &str = \"").nth(1).unwrap().split("\";").next().unwrap().to_string();
        let mut missing = vec![];
        for n in names.replace('\\', " ").split_whitespace().chain(["sum", "avg", "count", "fractileexc", "linest_r2", "xirr", "xnpv", "sterr"]) {
            if !doc.contains(&format!("`{n}(")) && !doc.contains(&format!("`{n}`")) && !doc.contains(&format!(" {n}(")) && !doc.contains(&format!("`{n},")) {
                missing.push(n.to_string());
            }
        }
        assert!(missing.is_empty(), "undocumented functions: {missing:?}");
    }

    fn blocks(kind: &str) -> Vec<(&'static str, String)> {
        let mut out = vec![];
        for d in &DOCS {
            let mut it = d.text.split("```");
            it.next();
            while let (Some(code), _) = (it.next(), it.next()) {
                if let Some(body) = code.strip_prefix(kind).and_then(|b| b.strip_prefix('\n')) {
                    out.push((d.topic, body.to_string()));
                }
            }
        }
        out
    }

    /// The `qlik` examples run without errors or warnings; the excerpts pass the check.
    #[test]
    fn documentation_examples() {
        let runnable = blocks("qlik");
        assert!(runnable.len() > 15, "{}", runnable.len());
        for (topic, code) in runnable {
            let warned = Arc::new(Mutex::new(vec![]));
            let w = warned.clone();
            let mut o = Options::new(code.clone(), std::env::temp_dir().join("doc.qvs"));
            o.preview = 1;
            let log = Arc::new(move |l: Level, s: &str| {
                if l != Level::Info {
                    w.lock().unwrap().push(s.to_string())
                }
            });
            let r = job::run(&o, log, Default::default());
            assert!(r.is_ok(), "{topic}:\n{code}\n=> {}", r.err().unwrap().msg);
            assert!(warned.lock().unwrap().is_empty(), "{topic}:\n{code}\n=> {:?}", warned.lock().unwrap());
            assert!(job::check(&code).unwrap().is_empty(), "{topic}:\n{code}");
        }
        let extracts = blocks("qlik-excerpt");
        assert!(extracts.len() >= 3);
        for (topic, code) in extracts {
            let p = job::check(&code).unwrap();
            assert!(p.is_empty(), "{topic}:\n{code}\n=> {p:?}");
        }
    }

    #[test]
    fn searching() {
        let h = search("APPLYMAP");
        assert!(h.first().is_some_and(|x| x.0.to_lowercase().contains("applymap")), "{:?}", h.iter().map(|x| &x.0).collect::<Vec<_>>());
        assert!(!search("crosstable").is_empty());
        assert!(!search("séparator").is_empty(), "accents are ignored");
    }
}
