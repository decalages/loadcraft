//! Qlik dual values: a number and/or a text representation.
use std::fmt;
use std::rc::Rc;

/// Script error. `code` follows the ScriptError code table in the documentation.
#[derive(Debug, Clone)]
pub struct QErr {
    pub code: i32,
    pub msg: String,
}
pub type R<T> = Result<T, QErr>;

pub const E_GENERAL: i32 = 1;
pub const E_SYNTAX: i32 = 2;
pub const E_DB: i32 = 5;
pub const E_FILE: i32 = 8;
pub const E_NODB: i32 = 9;
pub const E_TABLE: i32 = 10;
pub const E_FIELD: i32 = 11;
pub const E_FORMAT: i32 = 12;
pub const E_SEMANTIC: i32 = 16;
/// Stop requested by the user; never absorbed by ErrorMode=0
pub const E_CANCEL: i32 = 1000;

impl fmt::Display for QErr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.msg)
    }
}
impl std::error::Error for QErr {}

pub fn err<T>(code: i32, msg: impl Into<String>) -> R<T> {
    Err(QErr { code, msg: msg.into() })
}
pub trait Ctxt<T> {
    fn ctx(self, code: i32, what: impl fmt::Display) -> R<T>;
}
impl<T, E: fmt::Display> Ctxt<T> for Result<T, E> {
    fn ctx(self, code: i32, what: impl fmt::Display) -> R<T> {
        self.map_err(|e| QErr { code, msg: format!("{what}: {e}") })
    }
}

/// Display kind of a dual value; used to choose the SQL type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Date,
    Time,
    Timestamp,
    Interval,
    Money,
}

/// Format that produced the text of a dual value; written in the header of QVD files.
#[derive(Debug, PartialEq)]
pub struct Fmt {
    /// Never `Plain`: `Date(x, 'MM/YYYY')` is a date here, even though its value is exported as text
    pub kind: Kind,
    pub pattern: String,
    pub dec: String,
    pub thou: String,
}

impl Fmt {
    /// Date, time or interval format (no separators, like Qlik).
    pub fn new(kind: Kind, pattern: impl Into<String>) -> Rc<Fmt> {
        Rc::new(Fmt { kind, pattern: pattern.into(), dec: String::new(), thou: String::new() })
    }
}

#[derive(Debug)]
pub struct Dual {
    pub n: f64,
    pub text: String,
    pub kind: Kind,
    /// `None` when the format is unknown
    pub fmt: Option<Rc<Fmt>>,
}

impl PartialEq for Dual {
    fn eq(&self, o: &Dual) -> bool {
        self.n == o.n && self.text == o.text && self.kind == o.kind
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Num(f64),
    Str(Rc<str>),
    Dual(Rc<Dual>),
}

/// Identity of a value for joins, DISTINCT, Exists...
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Null,
    Num(u64),
    Str(Rc<str>),
}

/// Text of a number: 14 significant digits, like Qlik.
pub fn num_text(n: f64) -> String {
    if n == 0.0 {
        return "0".into();
    }
    if !n.is_finite() {
        return String::new();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let e = format!("{:.13e}", n);
    let (m, x) = e.split_once('e').unwrap();
    let x: i32 = x.parse().unwrap();
    if (-5..15).contains(&x) {
        let s = format!("{:.*}", (13 - x).max(0) as usize, n);
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    } else {
        format!("{}e{}{:03}", m.trim_end_matches('0').trim_end_matches('.'), if x < 0 { '-' } else { '+' }, x.abs())
    }
}

/// Removes binary noise (0.15000000000000002 -> 0.15).
pub fn tidy(n: f64) -> f64 {
    if n == 0.0 || !n.is_finite() || n.fract() == 0.0 {
        n
    } else {
        format!("{:.14e}", n).parse().unwrap_or(n)
    }
}

impl Value {
    pub fn str(s: impl AsRef<str>) -> Value {
        Value::Str(Rc::from(s.as_ref()))
    }
    pub fn num(n: f64) -> Value {
        if n.is_finite() {
            Value::Num(if n == 0.0 { 0.0 } else { n })
        } else {
            Value::Null
        }
    }
    pub fn bool(b: bool) -> Value {
        Value::Num(if b { -1.0 } else { 0.0 })
    }
    pub fn dual(n: f64, text: impl Into<String>, kind: Kind) -> Value {
        Value::formatted(n, text, kind, None)
    }
    /// Dual value whose text comes from a known format.
    pub fn formatted(n: f64, text: impl Into<String>, kind: Kind, fmt: Option<Rc<Fmt>>) -> Value {
        if !n.is_finite() {
            return Value::Null;
        }
        let text = text.into();
        if kind == Kind::Plain && text == num_text(n) {
            return Value::Num(n);
        }
        Value::Dual(Rc::new(Dual { n, text, kind, fmt }))
    }
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }
    pub fn text(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Num(n) => num_text(*n),
            Value::Str(s) => s.to_string(),
            Value::Dual(d) => d.text.clone(),
        }
    }
    /// Stored numeric part, without interpreting the text.
    pub fn raw_num(&self) -> Option<f64> {
        match self {
            Value::Num(n) => Some(*n),
            Value::Dual(d) => Some(d.n),
            _ => None,
        }
    }
    pub fn key(&self) -> Key {
        match self {
            Value::Null => Key::Null,
            Value::Num(n) => Key::Num(n.to_bits()),
            Value::Dual(d) => Key::Num(if d.n == 0.0 { 0 } else { d.n.to_bits() }),
            Value::Str(s) => {
                // A text that is the exact spelling of a number links to that number;
                // “0102” stays distinct from “102”.
                let b = s.as_bytes();
                if !b.is_empty() && b.len() < 16 && (b[0].is_ascii_digit() || b[0] == b'-') {
                    if let Ok(n) = s.parse::<f64>() {
                        if num_text(n) == **s {
                            return Key::Num(if n == 0.0 { 0 } else { n.to_bits() });
                        }
                    }
                }
                Key::Str(s.clone())
            }
        }
    }
}
