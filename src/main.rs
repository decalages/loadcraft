use clap::{Parser, Subcommand};
use loadcraft::export::{Dialect, DualMode, IfExists};
use loadcraft::job::{self, Level, Options, Preview};
use loadcraft::QErr;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(name = "loadcraft", version, about = "Runs a Qlik load script and saves its tables to SQL")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a script and export the resulting tables
    Run(Box<Run>),
    /// Check a script's syntax without running it
    Check { script: PathBuf },
    /// MCP server on standard input and output, for agents (Claude, Cursor…)
    Mcp(Mcp),
}

#[derive(clap::Args)]
struct Mcp {
    /// Root folder: agents only read and write inside this folder
    #[arg(long, default_value = ".", value_name = "FOLDER")]
    root: PathBuf,
    /// MySQL destination offered to agents, referred to by name (repeatable)
    #[arg(long, value_name = "NAME=URL")]
    mysql: Vec<String>,
    /// Source of the scripts' SELECTs: NAME=mysql://... or NAME=sqlite:file (repeatable)
    #[arg(long, value_name = "NAME=URL")]
    connect: Vec<String>,
    /// Folder of a lib:// connection, relative to the root (repeatable)
    #[arg(long, value_name = "NAME=FOLDER")]
    lib: Vec<String>,
    /// Replace the start of a path, e.g. 'C:\Data=data' (repeatable)
    #[arg(long, value_name = "FROM=TO")]
    path: Vec<String>,
    /// Maximum number of preview rows per table
    #[arg(long, default_value = "200", value_name = "N")]
    max_rows: usize,
}

fn mcp(a: Mcp) -> Result<(), QErr> {
    let pairs = |l: &[String], o: &str| job::pairs(l.iter().map(|s| s.as_str()), o);
    let root = a.root.clone();
    let under = |l: Vec<(String, String)>| l.into_iter().map(|(n, d)| (n, root.join(d).display().to_string())).collect();
    loadcraft::mcp::serve(loadcraft::mcp::Config {
        mysql: pairs(&a.mysql, "--mysql")?,
        connections: pairs(&a.connect, "--connect")?,
        libs: under(pairs(&a.lib, "--lib")?),
        paths: under(pairs(&a.path, "--path")?),
        max_rows: a.max_rows,
        root: a.root,
    })
}

#[derive(clap::Args)]
struct Run {
    /// Qlik script (.qvs, .txt)
    script: PathBuf,
    /// Save to a MySQL/MariaDB database: mysql://user:password@host:3306/database
    #[arg(long, env = "LOADCRAFT_MYSQL", hide_env_values = true, value_name = "URL")]
    mysql: Option<String>,
    /// Save to a SQLite file
    #[arg(long, value_name = "FILE")]
    sqlite: Option<PathBuf>,
    /// Write a .sql file
    #[arg(long, value_name = "FILE")]
    sql: Option<PathBuf>,
    /// Write one CSV file per table in this folder (UTF-8)
    #[arg(long, value_name = "FOLDER")]
    csv: Option<PathBuf>,
    /// CSV separator: one character, or “tab”
    #[arg(long, default_value = ";", value_parser = separator)]
    csv_separator: char,
    /// Compress the CSV files with gzip (.csv.gz)
    #[arg(long)]
    csv_gzip: bool,
    /// Dialect of the .sql file
    #[arg(long, value_enum, default_value = "mysql")]
    dialect: Dialect,
    /// What to do if a table already exists in the database
    #[arg(long, value_enum, default_value = "fail")]
    if_exists: IfExists,
    /// Handling of dual values (number + text)
    #[arg(long, value_enum, default_value = "auto")]
    dual: DualMode,
    /// Prefix added to the SQL table names
    #[arg(long, default_value = "")]
    table_prefix: String,
    /// Export only these tables
    #[arg(long, value_delimiter = ',', value_name = "T1,T2")]
    tables: Vec<String>,
    /// Folder of a lib:// connection (repeatable)
    #[arg(long, value_name = "NAME=FOLDER")]
    lib: Vec<String>,
    /// Replace the start of a path, e.g. 'C:\Data=./data' (repeatable)
    #[arg(long, value_name = "FROM=TO")]
    path: Vec<String>,
    /// Source of SELECTs: NAME=mysql://... or NAME=sqlite:file (NAME * = default)
    #[arg(long, value_name = "NAME=URL")]
    connect: Vec<String>,
    /// Set a variable before the run (repeatable)
    #[arg(short = 'v', long = "var", value_name = "NAME=VALUE")]
    vars: Vec<String>,
    /// Working directory (the script's folder by default)
    #[arg(long, value_name = "FOLDER")]
    workdir: Option<PathBuf>,
    /// Show the first N rows of each table
    #[arg(long, value_name = "N")]
    preview: Option<usize>,
    /// Allow the EXECUTE statement (system commands)
    #[arg(long)]
    allow_execute: bool,
    /// Show only errors and warnings
    #[arg(short, long)]
    quiet: bool,
}

fn run(a: Run) -> Result<(), QErr> {
    let (script, _) = job::read_script(&a.script)?;
    let pairs = |l: &[String], o: &str| job::pairs(l.iter().map(|s| s.as_str()), o);
    let nowhere = a.sql.is_none() && a.csv.is_none() && a.sqlite.is_none() && a.mysql.is_none() && a.preview.is_none();
    let o = Options {
        workdir: a.workdir,
        mysql: a.mysql,
        sqlite: a.sqlite,
        sql: a.sql.map(|p| (p, a.dialect)),
        csv: a.csv.map(|dir| loadcraft::export::Csv { dir, separator: a.csv_separator, gzip: a.csv_gzip }),
        if_exists: a.if_exists,
        dual: a.dual,
        table_prefix: a.table_prefix,
        tables: a.tables,
        libs: pairs(&a.lib, "--lib")?,
        paths: pairs(&a.path, "--path")?,
        connections: pairs(&a.connect, "--connect")?,
        vars: pairs(&a.vars, "--var")?,
        allow_execute: a.allow_execute,
        preview: a.preview.unwrap_or(0),
        ..Options::new(script, a.script)
    };
    let quiet = a.quiet;
    let log = move |l: Level, s: &str| match l {
        Level::Info if quiet => {}
        Level::Warn => eprintln!("Warning: {s}"),
        _ => eprintln!("{s}"),
    };
    let r = job::run(&o, std::sync::Arc::new(log), Default::default())?;
    if a.preview.is_some() {
        r.tables.iter().for_each(preview);
    }
    log(Level::Info, &format!("Script finished: {} table(s), {} row(s), {} ignored error(s)", r.tables.len(), r.rows(), r.errors));
    r.saved?.iter().for_each(|s| log(Level::Info, s));
    if nowhere {
        log(Level::Info, "No destination: add --mysql, --sqlite, --sql, --csv or --preview");
    }
    Ok(())
}

fn preview(p: &Preview) {
    println!("\n{} ({} rows)", p.name, p.total);
    let head: Vec<String> = p.columns.iter().map(|c| c.name.clone()).collect();
    let body: Vec<Vec<String>> = p
        .rows
        .iter()
        .map(|r| r.iter().map(|c| c.as_ref().map_or("NULL".into(), |s| s.replace(['\n', '\r', '\t'], " "))).collect())
        .collect();
    let w: Vec<usize> = (0..head.len())
        .map(|i| body.iter().map(|r| r[i].chars().count()).chain([head[i].chars().count()]).max().unwrap_or(0).min(40))
        .collect();
    let line = |r: &[String]| {
        r.iter().zip(&w).map(|(s, w)| format!("{:<w$}", s.chars().take(40).collect::<String>(), w = *w)).collect::<Vec<_>>().join(" | ")
    };
    println!("{}", line(&head));
    println!("{}", w.iter().map(|w| "-".repeat(*w)).collect::<Vec<_>>().join("-+-"));
    body.iter().for_each(|r| println!("{}", line(r)));
}

fn separator(s: &str) -> Result<char, String> {
    let mut c = s.chars();
    match (s, c.next(), c.next()) {
        ("tab", _, _) => Ok('\t'),
        (_, Some(c), None) if !matches!(c, '"' | '\n' | '\r') => Ok(c),
        _ => Err("a single character (other than \" or a line break), or “tab”".into()),
    }
}

fn check(script: &PathBuf) -> Result<(), QErr> {
    let l = job::check(&job::read_script(script)?.0)?;
    l.iter().for_each(|m| println!("{m}"));
    if l.is_empty() {
        println!("No problems found (statements containing $(...) are only checked at run time)");
        return Ok(());
    }
    Err(QErr { code: 2, msg: format!("{} problem(s) found", l.len()) })
}

fn main() -> ExitCode {
    let r = match Cli::parse().cmd {
        Cmd::Run(a) => run(*a),
        Cmd::Check { script } => check(&script),
        Cmd::Mcp(a) => mcp(a),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {}", e.msg);
            ExitCode::FAILURE
        }
    }
}
