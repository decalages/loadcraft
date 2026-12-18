//! Shared run state: tables, variables, mapping tables.
use std::sync::{atomic::AtomicBool, Arc};
use crate::env::NumEnv;
use crate::value::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

pub type Row = Vec<Value>;

#[derive(Debug, Clone)]
pub struct Table {
    pub name: String,
    pub fields: Vec<String>,
    pub rows: Rc<Vec<Row>>,
    pub comment: Option<String>,
}
impl Table {
    pub fn col(&self, f: &str) -> Option<usize> {
        self.fields.iter().position(|x| x == f)
    }
}

#[derive(Debug, Default)]
pub struct Mapping {
    pub map: HashMap<Key, Value>,
    pub list: Vec<(String, Value)>,
}

pub struct State {
    /// Set to true to interrupt the run
    pub cancel: Arc<AtomicBool>,
    pub tables: Vec<Table>,
    /// Logical index of the last table created or added to
    pub last_table: Option<String>,
    pub maps: HashMap<String, Mapping>,
    pub vars: BTreeMap<String, Value>,
    pub env: NumEnv,
    pub autonum: RefCell<HashMap<String, HashMap<Key, usize>>>,
    pub rng: Cell<u64>,
    pub start: f64,
    pub script_path: PathBuf,
    /// File being loaded: (path as written, real path)
    pub cur_file: Option<(String, PathBuf)>,
    pub connection: Option<String>,
    pub resolver: crate::paths::Resolver,
}

impl State {
    pub fn check_cancel(&self) -> R<()> {
        if self.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return err(E_CANCEL, "Run interrupted");
        }
        Ok(())
    }
    pub fn table(&self, n: &str) -> Option<&Table> {
        self.tables.iter().find(|t| t.name == n)
    }
    pub fn table_or_err(&self, n: &str) -> R<&Table> {
        self.table(n).ok_or_else(|| {
            let near = self.tables.iter().find(|t| t.name.eq_ignore_ascii_case(n));
            let hint = match near {
                Some(t) => format!(" (names are case-sensitive: “{}” exists)", t.name),
                None => String::new(),
            };
            QErr { code: E_TABLE, msg: format!("Table not found: “{n}”{hint}") }
        })
    }
    pub fn var(&self, n: &str) -> Option<&Value> {
        self.vars.get(n)
    }
    pub fn set_var(&mut self, n: &str, v: Value) {
        self.vars.insert(n.to_string(), v);
        if crate::env::DEFAULTS.iter().any(|d| d.0.eq_ignore_ascii_case(n)) {
            self.rebuild_env();
        }
    }
    pub fn rebuild_env(&mut self) {
        let vars = &self.vars;
        self.env = NumEnv::build(|k| {
            vars.get(k).or_else(|| vars.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|x| x.1)).map(|v| v.text())
        });
    }
    pub fn rand(&self) -> f64 {
        let mut x = self.rng.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }
}
