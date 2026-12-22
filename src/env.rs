//! Number interpretation variables (DecimalSep, DateFormat...), conversion
//! text -> number and formatting number -> text.
use crate::date::{DateFmt, Names};
use crate::value::*;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct NumEnv {
    pub dec: String,
    pub thou: String,
    pub mdec: String,
    pub mthou: String,
    pub money_fmt: String,
    money_affix: (String, String),
    pub date: DateFmt,
    pub time: DateFmt,
    pub ts: DateFmt,
    /// Default formats, as recorded in the values they produce
    pub date_fmt: Rc<Fmt>,
    pub time_fmt: Rc<Fmt>,
    pub ts_fmt: Rc<Fmt>,
    pub interval_fmt: Rc<Fmt>,
    pub names: Names,
    pub first_week_day: i64,
    pub broken_weeks: bool,
    pub reference_day: i64,
}

pub const DEFAULTS: &[(&str, &str)] = &[
    ("ThousandSep", ","),
    ("DecimalSep", "."),
    ("MoneyThousandSep", ","),
    ("MoneyDecimalSep", "."),
    ("MoneyFormat", "#,##0.00"),
    ("TimeFormat", "hh:mm:ss"),
    ("DateFormat", "YYYY-MM-DD"),
    ("TimestampFormat", "YYYY-MM-DD hh:mm:ss[.fff]"),
    ("FirstWeekDay", "0"),
    ("BrokenWeeks", "0"),
    ("ReferenceDay", "4"),
    ("FirstMonthOfYear", "1"),
    ("MonthNames", "Jan;Feb;Mar;Apr;May;Jun;Jul;Aug;Sep;Oct;Nov;Dec"),
    ("LongMonthNames", "January;February;March;April;May;June;July;August;September;October;November;December"),
    ("DayNames", "Mon;Tue;Wed;Thu;Fri;Sat;Sun"),
    ("LongDayNames", "Monday;Tuesday;Wednesday;Thursday;Friday;Saturday;Sunday"),
];

impl NumEnv {
    /// `get` reads a script variable; if missing, the default value applies.
    pub fn build(get: impl Fn(&str) -> Option<String>) -> NumEnv {
        let g = |k: &str| get(k).unwrap_or_else(|| DEFAULTS.iter().find(|d| d.0 == k).unwrap().1.to_string());
        let list = |k: &str| g(k).split(';').map(|s| s.trim().to_string()).collect::<Vec<_>>();
        let int = |k: &str| g(k).trim().parse::<i64>().unwrap_or(0);
        let money_fmt = g("MoneyFormat");
        let first = money_fmt.split(';').next().unwrap_or("").to_string();
        let a = first.find(['#', '0']).unwrap_or(0);
        let b = first.rfind(['#', '0']).map(|i| i + 1).unwrap_or(0);
        NumEnv {
            dec: g("DecimalSep"),
            thou: g("ThousandSep"),
            mdec: g("MoneyDecimalSep"),
            mthou: g("MoneyThousandSep"),
            money_affix: (first[..a].trim().to_string(), first[b..].trim().to_string()),
            money_fmt: first,
            date: DateFmt::new(&g("DateFormat")),
            time: DateFmt::new(&g("TimeFormat")),
            ts: DateFmt::new(&g("TimestampFormat")),
            date_fmt: Fmt::new(Kind::Date, g("DateFormat")),
            time_fmt: Fmt::new(Kind::Time, g("TimeFormat")),
            ts_fmt: Fmt::new(Kind::Timestamp, g("TimestampFormat")),
            interval_fmt: Fmt::new(Kind::Interval, g("TimeFormat")),
            names: Names {
                months: list("MonthNames"),
                long_months: list("LongMonthNames"),
                days: list("DayNames"),
                long_days: list("LongDayNames"),
            },
            first_week_day: int("FirstWeekDay").rem_euclid(7),
            broken_weeks: int("BrokenWeeks") != 0,
            reference_day: int("ReferenceDay").clamp(1, 7),
        }
    }

    /// Interprets a text read from a source (number, date, time, money).
    pub fn interpret(&self, s: &str) -> Value {
        match self.parse_any(s) {
            Some((n, k)) => Value::formatted(n, s, k, self.default_fmt(k)),
            None => Value::str(s),
        }
    }

    fn parse_any(&self, s: &str) -> Option<(f64, Kind)> {
        let t = s.trim();
        if !t.bytes().any(|b| b.is_ascii_digit()) || t.len() > 60 {
            return None;
        }
        if let Some(n) = parse_number(t, &self.dec, &self.thou) {
            return Some((n, Kind::Plain));
        }
        if let Some(n) = self.date.parse(t, &self.names) {
            return Some((n, Kind::Date));
        }
        if let Some(n) = self.ts.parse(t, &self.names) {
            return Some((n, Kind::Timestamp));
        }
        if let Some(n) = self.time.parse(t, &self.names) {
            return Some((n, Kind::Time));
        }
        let (p, q) = &self.money_affix;
        if !p.is_empty() || !q.is_empty() {
            let (neg, u) = match t.strip_prefix('-') {
                Some(r) => (true, r),
                None => (false, t),
            };
            let u = u.strip_prefix(p.as_str()).and_then(|u| u.strip_suffix(q.as_str()))?;
            let n = parse_number(u.trim(), &self.mdec, &self.mthou)?;
            return Some((if neg { -n } else { n }, Kind::Money));
        }
        None
    }

    /// Numeric value of an operand; a text is interpreted on the fly.
    pub fn num(&self, v: &Value) -> Option<f64> {
        match v {
            Value::Null => None,
            Value::Num(n) => Some(*n),
            Value::Dual(d) => Some(d.n),
            Value::Str(s) => self.parse_any(s).map(|x| x.0),
        }
    }

    pub fn truth(&self, v: &Value) -> bool {
        self.num(v).is_some_and(|n| n != 0.0)
    }

    pub fn fmt_date(&self, n: f64) -> Value {
        Value::formatted(n, self.date.format(n, &self.names), Kind::Date, Some(self.date_fmt.clone()))
    }
    pub fn fmt_ts(&self, n: f64) -> Value {
        Value::formatted(n, self.ts.format(n, &self.names), Kind::Timestamp, Some(self.ts_fmt.clone()))
    }
    pub fn fmt_time(&self, n: f64) -> Value {
        Value::formatted(n, self.time.format(n, &self.names), Kind::Time, Some(self.time_fmt.clone()))
    }
    pub fn fmt_interval(&self, n: f64) -> Value {
        Value::formatted(n, self.time.format_interval(n, &self.names), Kind::Interval, Some(self.interval_fmt.clone()))
    }
    /// Format set by the script variables (DateFormat, MoneyFormat...) for this kind of value.
    pub fn default_fmt(&self, k: Kind) -> Option<Rc<Fmt>> {
        Some(match k {
            Kind::Plain => return None,
            Kind::Date => self.date_fmt.clone(),
            Kind::Time => self.time_fmt.clone(),
            Kind::Timestamp => self.ts_fmt.clone(),
            Kind::Interval => self.interval_fmt.clone(),
            Kind::Money => Rc::new(Fmt { kind: k, pattern: self.money_fmt.clone(), dec: self.mdec.clone(), thou: self.mthou.clone() }),
        })
    }
    /// Text of a number in a given format.
    pub fn apply(&self, n: f64, f: &Fmt) -> String {
        match f.kind {
            Kind::Plain | Kind::Money => format_number(n, &f.pattern, &f.dec, &f.thou),
            Kind::Interval => DateFmt::new(&f.pattern).format_interval(n, &self.names),
            _ => DateFmt::new(&f.pattern).format(n, &self.names),
        }
    }
}

/// Parses a number. Thousands are accepted only in groups of three digits.
pub fn parse_number(s: &str, dec: &str, thou: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.is_empty() {
        return None;
    }
    let neg = b[0] == b'-';
    let body = if neg || b[0] == b'+' { &s[1..] } else { s };
    if !body.starts_with(|c: char| c.is_ascii_digit()) && !(!dec.is_empty() && body.starts_with(dec)) && !body.starts_with('.') {
        return None;
    }
    let (mant, exp) = match body.find(['e', 'E']) {
        Some(p) => {
            let x = &body[p + 1..];
            let d = x.strip_prefix(['+', '-']).unwrap_or(x);
            if d.is_empty() || !d.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            (&body[..p], x)
        }
        None => (body, ""),
    };
    let point = if !dec.is_empty() && mant.contains(dec) {
        dec
    } else if thou != "." {
        "."
    } else {
        ""
    };
    let (int, frac) = match point {
        "" => (mant, ""),
        p => mant.split_once(p).unwrap_or((mant, "")),
    };
    if !frac.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut clean = String::with_capacity(int.len());
    let nbsp = thou.trim().is_empty() && !thou.is_empty() && int.contains(['\u{a0}', '\u{202f}', ' ']);
    if !thou.is_empty() && (int.contains(thou) || nbsp) {
        let parts: Vec<&str> =
            if nbsp { int.split(['\u{a0}', '\u{202f}', ' ']).collect() } else { int.split(thou).collect() };
        if parts[0].is_empty() || parts[0].len() > 3 || parts[1..].iter().any(|p| p.len() != 3) {
            return None;
        }
        clean.extend(parts);
    } else {
        clean.push_str(int);
    }
    if !clean.bytes().all(|c| c.is_ascii_digit()) || (clean.is_empty() && frac.is_empty()) {
        return None;
    }
    let mut t = format!("{}{}.{}", if neg { "-" } else { "" }, if clean.is_empty() { "0" } else { &clean }, frac);
    if !exp.is_empty() {
        t = format!("{}e{exp}", t.trim_end_matches('.'));
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}

/// Formats a number with a Qlik mask (`#,##0.00`, `0.0%`, `000`...).
pub fn format_number(n: f64, fmt: &str, dec: &str, thou: &str) -> String {
    let up = fmt.to_uppercase();
    for (tag, radix) in [("(HEX)", 16), ("(BIN)", 2), ("(OCT)", 8)] {
        if up.contains(tag) {
            let i = n as i64;
            return match radix {
                16 if fmt.contains("HEX") => format!("{i:X}"),
                16 => format!("{i:x}"),
                2 => format!("{i:b}"),
                _ => format!("{i:o}"),
            };
        }
    }
    let mut it = fmt.split(';');
    let (pos, negf) = (it.next().unwrap_or(""), it.next());
    let use_neg = n < 0.0 && negf.is_some_and(|f| f.contains(['0', '#']));
    let f = if use_neg { negf.unwrap() } else { pos };
    let (Some(a), Some(b)) = (f.find(['#', '0']), f.rfind(['#', '0'])) else {
        return num_text(n);
    };
    let mut start = a;
    if !dec.is_empty() && f[..a].ends_with(dec) {
        start = a - dec.len();
    }
    let (prefix, core, suffix) = (&f[..start], &f[start..=b], &f[b + 1..]);
    let (int, frac) = if dec.is_empty() { (core, "") } else { core.rsplit_once(dec).unwrap_or((core, "")) };
    let group = !thou.is_empty() && int.contains(thou);
    let min_int = int.chars().filter(|c| *c == '0').count();
    let max_frac = frac.chars().filter(|c| matches!(c, '0' | '#')).count();
    let min_frac = frac.rfind('0').map(|p| frac[..=p].chars().filter(|c| matches!(c, '0' | '#')).count()).unwrap_or(0);
    let mut v = n.abs();
    if f.contains('%') {
        v *= 100.0;
    }
    // Round half up despite the binary representation (2.675 -> 2.68).
    let p = 10f64.powi(max_frac as i32);
    if v * p < 1e15 {
        v = (tidy(v * p) + 0.5).floor() / p;
    }
    let s = format!("{:.*}", max_frac, v);
    let (i, fr) = s.split_once('.').unwrap_or((&s, ""));
    let zero = i.bytes().chain(fr.bytes()).all(|c| c == b'0');
    let mut i = if i == "0" { String::new() } else { i.to_string() };
    while i.len() < min_int {
        i.insert(0, '0');
    }
    if group {
        let mut g = String::new();
        for (k, c) in i.chars().enumerate() {
            if k > 0 && (i.len() - k) % 3 == 0 {
                g += thou;
            }
            g.push(c);
        }
        i = g;
    }
    let mut fr = fr.to_string();
    while fr.len() > min_frac && fr.ends_with('0') {
        fr.pop();
    }
    if i.is_empty() && fr.is_empty() {
        i.push('0');
    }
    let num = if fr.is_empty() { i } else { format!("{i}{dec}{fr}") };
    if n < 0.0 && !use_neg && !zero {
        // Like Qlik: $-59.18
        format!("{prefix}-{num}{suffix}")
    } else {
        format!("{prefix}{num}{suffix}")
    }
}
