//! Reading table files: delimited text, fixed width, Excel, QVD.
use crate::env::NumEnv;
use crate::expr::{Parser, T};
use crate::state::Row;
use crate::value::*;
use calamine::{open_workbook_auto, Data, Reader};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub enum Span {
    Bytes(usize),
    Lines(usize),
}

/// Format specification `(txt, utf8, delimiter is ';', ...)`.
#[derive(Debug, Clone)]
pub struct Spec {
    pub format: String,
    pub charset: Option<String>,
    pub delim: String,
    pub labels: bool,
    pub header: Span,
    pub record: Span,
    pub table: Option<String>,
    pub comment: Option<String>,
    pub quotes: bool,
    pub msq: bool,
}
impl Default for Spec {
    fn default() -> Self {
        Spec {
            format: String::new(),
            charset: None,
            delim: ",".into(),
            labels: true,
            header: Span::Lines(0),
            record: Span::Lines(1),
            table: None,
            comment: None,
            quotes: true,
            msq: false,
        }
    }
}

pub struct Data_ {
    pub fields: Vec<String>,
    pub rows: Vec<Row>,
}

impl Spec {
    /// Reads the format parenthesis if present.
    pub fn parse(p: &mut Parser) -> R<Spec> {
        let mut s = Spec::default();
        if !p.op("(") {
            return Ok(s);
        }
        let span = |p: &mut Parser| -> R<Span> {
            if p.kw("line") {
                return Ok(Span::Lines(1));
            }
            match p.next() {
                T::Num(n) => Ok(if p.kw("lines") || p.kw("line") { Span::Lines(n as usize) } else { Span::Bytes(n as usize) }),
                _ => p.unexpected("number expected"),
            }
        };
        while !p.op(")") {
            if p.op(",") {
                continue;
            }
            let T::Id(w, _) = p.next() else { return p.unexpected("invalid format specification") };
            let w = w.to_lowercase();
            match w.as_str() {
                "txt" | "fix" | "biff" | "ooxml" | "qvd" | "csv" => s.format = w,
                "dif" | "html" | "xml" | "xmlsimple" | "xmlsax" | "kml" | "qvx" | "parquet" | "json" => {
                    return err(E_FORMAT, format!("Unsupported file format: {w}"))
                }
                "ansi" | "oem" | "mac" | "utf8" | "unicode" | "symbol" => s.charset = Some(w),
                "utf" => {
                    p.op("-");
                    p.next();
                    s.charset = Some("utf8".into());
                }
                "codepage" => {
                    p.kw("is");
                    s.charset = Some(p.name()?);
                }
                "embedded" | "explicit" => {
                    p.kw("labels");
                }
                "no" => {
                    if p.kw("labels") {
                        s.labels = false
                    } else if p.kw("quotes") {
                        s.quotes = false
                    } else {
                        p.next();
                    }
                }
                "delimiter" => {
                    p.kw("is");
                    let d = match p.next() {
                        T::Str(d) | T::Id(d, _) => d,
                        T::Op(o) => o.to_string(),
                        T::Other(c) => c.to_string(),
                        _ => return p.unexpected("delimiter expected"),
                    };
                    s.delim = match d.as_str() {
                        "\\t" => "\t".into(),
                        "\\\\" => "\\".into(),
                        "spaces" => "spaces".into(),
                        x if x.starts_with("\\x") => {
                            let c = u32::from_str_radix(&x[2..], 16).ok().and_then(char::from_u32);
                            c.map(|c| c.to_string()).unwrap_or(d)
                        }
                        _ => d,
                    };
                }
                "header" => {
                    p.kw("is");
                    s.header = span(p)?
                }
                "record" => {
                    p.kw("is");
                    s.record = span(p)?
                }
                "table" => {
                    p.kw("is");
                    s.table = Some(p.name()?)
                }
                "comment" => {
                    p.kw("is");
                    s.comment = Some(p.name()?)
                }
                "msq" => s.msq = true,
                "url" | "useragent" => {
                    return err(E_FORMAT, "Web files are not supported")
                }
                "filters" | "compression" => {
                    return err(E_FORMAT, format!("Option “{w}” is not supported"))
                }
                _ => return p.unexpected(&format!("unknown format item “{w}”")),
            }
        }
        Ok(s)
    }
}

pub fn decode(b: &[u8], charset: Option<&str>) -> R<String> {
    if let Some(r) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Ok(String::from_utf8_lossy(r).into_owned());
    }
    if let Some(r) = b.strip_prefix(&[0xFF, 0xFE]) {
        return Ok(encoding_rs::UTF_16LE.decode_without_bom_handling(r).0.into_owned());
    }
    if let Some(r) = b.strip_prefix(&[0xFE, 0xFF]) {
        return Ok(encoding_rs::UTF_16BE.decode_without_bom_handling(r).0.into_owned());
    }
    let enc = match charset {
        None => {
            return Ok(match std::str::from_utf8(b) {
                Ok(s) => s.to_string(),
                Err(_) => encoding_rs::WINDOWS_1252.decode(b).0.into_owned(),
            })
        }
        Some("utf8") | Some("65001") => encoding_rs::UTF_8,
        Some("unicode") | Some("1200") => encoding_rs::UTF_16LE,
        Some("1201") => encoding_rs::UTF_16BE,
        Some("ansi") | Some("28591") | Some("symbol") => encoding_rs::WINDOWS_1252,
        Some("mac") | Some("10000") => encoding_rs::MACINTOSH,
        // Code pages 437 and 850 (DOS): missing from encoding_rs.
        Some(c) => match encoding_rs::Encoding::for_label(format!("windows-{c}").as_bytes())
            .or_else(|| match c {
                "28605" => Some(encoding_rs::ISO_8859_15),
                "866" => Some(encoding_rs::IBM866),
                "932" => Some(encoding_rs::SHIFT_JIS),
                "936" => Some(encoding_rs::GBK),
                "949" => Some(encoding_rs::EUC_KR),
                "950" => Some(encoding_rs::BIG5),
                _ => None,
            }) {
            Some(e) => e,
            None => return err(E_FORMAT, format!("Unsupported character set: {c}")),
        },
    };
    Ok(enc.decode(b).0.into_owned())
}

/// Interpretation options coming from script variables.
pub struct Opts<'a> {
    pub env: &'a NumEnv,
    pub verbatim: bool,
    pub null_interpret: Option<String>,
}
impl Opts<'_> {
    fn value(&self, s: &str) -> Value {
        let t = if self.verbatim { s } else { s.trim_matches(' ') };
        if self.null_interpret.as_deref() == Some(t) {
            return Value::Null;
        }
        self.env.interpret(t)
    }
}

fn split_records(text: &str, sp: &Spec) -> Vec<Vec<String>> {
    let c: Vec<char> = text.chars().collect();
    let spaces = sp.delim == "spaces";
    let d: Vec<char> = sp.delim.chars().collect();
    let is_d = |i: usize| -> usize {
        if spaces {
            let mut k = i;
            while k < c.len() && (c[k] == ' ' || (c[k] < ' ' && c[k] != '\n' && c[k] != '\r')) {
                k += 1;
            }
            k - i
        } else if !d.is_empty() && c[i..].starts_with(&d) {
            d.len()
        } else {
            0
        }
    };
    let mut out = vec![];
    let mut rec: Vec<String> = vec![];
    let mut i = 0;
    let mut line_start = true;
    while i < c.len() {
        if line_start {
            if let Some(cm) = sp.comment.as_ref().filter(|x| !x.is_empty()) {
                let k: Vec<char> = cm.chars().collect();
                if c[i..].starts_with(&k) {
                    while i < c.len() && c[i] != '\n' {
                        i += 1;
                    }
                    i += 1;
                    continue;
                }
            }
            line_start = false;
        }
        // Field: quotes accepted if they enclose the whole value.
        let mut j = i;
        while j < c.len() && c[j] == ' ' && is_d(j) == 0 {
            j += 1;
        }
        let mut field = None;
        if sp.quotes && j < c.len() && (c[j] == '"' || (c[j] == '\'' && !sp.msq)) {
            let q = c[j];
            let mut k = j + 1;
            let mut s = String::new();
            while k < c.len() {
                if c[k] == q {
                    if c.get(k + 1) == Some(&q) {
                        s.push(q);
                        k += 2;
                        continue;
                    }
                    break;
                }
                if c[k] == '\n' && q == '\'' {
                    k = c.len();
                    break;
                }
                s.push(c[k]);
                k += 1;
            }
            if k < c.len() {
                k += 1;
                while k < c.len() && c[k] == ' ' && is_d(k) == 0 {
                    k += 1;
                }
                if k >= c.len() || c[k] == '\n' || c[k] == '\r' || is_d(k) > 0 {
                    field = Some(s);
                    i = k;
                }
            }
        }
        let f = field.unwrap_or_else(|| {
            let st = i;
            while i < c.len() && c[i] != '\n' && is_d(i) == 0 {
                i += 1;
            }
            c[st..i].iter().collect::<String>().trim_end_matches('\r').to_string()
        });
        rec.push(f);
        if i < c.len() && c[i] == '\r' {
            i += 1;
        }
        if i >= c.len() || c[i] == '\n' {
            i += 1;
            out.push(std::mem::take(&mut rec));
            line_start = true;
        } else {
            i += is_d(i);
            if i >= c.len() {
                rec.push(String::new());
                out.push(std::mem::take(&mut rec));
            }
        }
    }
    out.retain(|r| !(r.len() == 1 && r[0].trim().is_empty()));
    out
}

fn skip_header(text: &str, h: &Span) -> String {
    match h {
        Span::Lines(n) => {
            let mut t = text;
            for _ in 0..*n {
                t = t.split_once('\n').map_or("", |x| x.1);
            }
            t.to_string()
        }
        Span::Bytes(n) => text.chars().skip(*n).collect(),
    }
}

/// Unique field names: Name, Name1, Name2...
fn unique(names: Vec<String>) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<String> = vec![];
    for (i, n) in names.into_iter().enumerate() {
        let n = if n.trim().is_empty() { format!("@{}", i + 1) } else { n.trim().to_string() };
        let mut m = n.clone();
        while out.contains(&m) {
            let k = seen.entry(n.clone()).or_insert(0);
            *k += 1;
            m = format!("{n}{k}");
        }
        out.push(m);
    }
    out
}

pub fn read_text(text: &str, sp: &Spec, o: &Opts) -> R<Data_> {
    let text = skip_header(text, &sp.header);
    let mut recs = split_records(&text, sp).into_iter();
    let (fields, mut width) = if sp.labels {
        let f = unique(recs.next().unwrap_or_default());
        let n = f.len();
        (f, n)
    } else {
        (vec![], 0)
    };
    let recs: Vec<Vec<String>> = recs.collect();
    let fields = if sp.labels {
        fields
    } else {
        width = recs.iter().map(|r| r.len()).max().unwrap_or(0);
        (1..=width).map(|i| format!("@{i}")).collect()
    };
    let rows = recs
        .into_iter()
        .map(|r| {
            let mut v: Row = r.iter().take(width).map(|s| o.value(s)).collect();
            v.resize(width, Value::Null);
            v
        })
        .collect();
    Ok(Data_ { fields, rows })
}

/// `cols`: `@1:5` positions requested by the LOAD statement.
pub fn read_fix(text: &str, sp: &Spec, cols: &[String], o: &Opts) -> R<Data_> {
    let text = skip_header(text, &sp.header);
    let recs: Vec<Vec<char>> = match sp.record {
        Span::Bytes(n) if n > 0 => {
            let c: Vec<char> = text.chars().collect();
            c.chunks(n).map(|x| x.to_vec()).collect()
        }
        Span::Lines(n) if n > 1 => {
            let l: Vec<&str> = text.lines().collect();
            l.chunks(n).map(|x| x.concat().chars().collect()).collect()
        }
        _ => text.lines().map(|l| l.chars().collect()).collect(),
    };
    let mut pos = vec![];
    for c in cols {
        let (a, b) = c[1..].split_once(':').unwrap_or((&c[1..], &c[1..]));
        let Ok(a) = a.parse::<usize>() else { return err(E_SYNTAX, format!("Invalid position: {c}")) };
        let (b, kind) = match b.char_indices().last() {
            Some((i, k)) if matches!(k.to_ascii_uppercase(), 'T' | 'I' | 'U' | 'R' | 'B') && i > 0 => (&b[..i], k.to_ascii_uppercase()),
            _ => (b, 'T'),
        };
        if kind != 'T' {
            return err(E_FORMAT, format!("Unsupported binary field: {c}"));
        }
        let b = if b.eq_ignore_ascii_case("n") { usize::MAX } else { b.parse().map_err(|_| QErr { code: E_SYNTAX, msg: format!("Invalid position: {c}") })? };
        if a == 0 || b < a {
            return err(E_SYNTAX, format!("Invalid position: {c}"));
        }
        pos.push((a - 1, b));
    }
    let rows = recs
        .iter()
        .filter(|r| !r.iter().all(|c| c.is_whitespace()))
        .map(|r| {
            pos.iter()
                .map(|(a, b)| o.value(&r[(*a).min(r.len())..(*b).min(r.len())].iter().collect::<String>()))
                .collect()
        })
        .collect();
    Ok(Data_ { fields: cols.to_vec(), rows })
}

pub fn read_excel(path: &Path, sp: &Spec, o: &Opts) -> R<Data_> {
    let mut wb = open_workbook_auto(path).ctx(E_FORMAT, format!("Unreadable workbook {}", path.display()))?;
    let names = wb.sheet_names().to_vec();
    let sheet = match &sp.table {
        None => names.first().cloned(),
        Some(t) => {
            let clean = t.trim_matches('\'').trim_end_matches('$');
            names
                .iter()
                .find(|n| *n == t || *n == clean || n.eq_ignore_ascii_case(clean))
                .cloned()
                .or_else(|| t.strip_prefix('@').and_then(|k| k.parse::<usize>().ok()).and_then(|k| names.get(k.wrapping_sub(1)).cloned()))
        }
    };
    let Some(sheet) = sheet else {
        return err(E_TABLE, format!("Sheet “{}” not found in {} (sheets: {})", sp.table.as_deref().unwrap_or(""), path.display(), names.join(", ")));
    };
    let range = wb.worksheet_range(&sheet).ctx(E_FORMAT, format!("Sheet “{sheet}”"))?;
    let (Some(_), Some(end)) = (range.start(), range.end()) else { return Ok(Data_ { fields: vec![], rows: vec![] }) };
    let env = o.env;
    let cell = |r: u32, c: u32| -> Value {
        match range.get_value((r, c)) {
            None | Some(Data::Empty) => {
                Value::Null
            }
            Some(Data::Int(i)) => Value::num(*i as f64),
            Some(Data::Float(f)) => Value::num(*f),
            Some(Data::Bool(b)) => Value::dual(if *b { 1.0 } else { 0.0 }, if *b { "True" } else { "False" }, Kind::Plain),
            Some(Data::DateTime(d)) => {
                let f = d.as_f64();
                if d.is_duration() {
                    Value::dual(f, env.time.format_interval(f, &env.names), Kind::Interval)
                } else if f < 1.0 {
                    Value::dual(f, env.time.format(f, &env.names), Kind::Time)
                } else if f.fract() == 0.0 {
                    env.fmt_date(f)
                } else {
                    env.fmt_ts(f)
                }
            }
            Some(Data::DateTimeIso(s)) => crate::date::parse_iso(s).map_or(Value::str(s), |f| if f.fract() == 0.0 { env.fmt_date(f) } else { env.fmt_ts(f) }),
            Some(Data::DurationIso(s)) => Value::str(s),
            Some(Data::Error(_)) => Value::Null,
            Some(Data::String(s)) => o.value(s),
        }
    };
    let skip = match sp.header {
        Span::Lines(n) | Span::Bytes(n) => n as u32,
    };
    let width = end.1 + 1;
    let letter = |mut i: u32| {
        let mut s = String::new();
        loop {
            s.insert(0, (b'A' + (i % 26) as u8) as char);
            if i < 26 {
                return s;
            }
            i = i / 26 - 1;
        }
    };
    let (fields, first) = if sp.labels {
        (unique((0..width).map(|c| { let t = cell(skip, c).text(); if t.trim().is_empty() { letter(c) } else { t } }).collect()), skip + 1)
    } else {
        ((0..width).map(letter).collect(), skip)
    };
    let rows = (first..=end.0)
        .map(|r| (0..width).map(|c| cell(r, c)).collect::<Row>())
        .filter(|r| !r.iter().all(|v| v.is_null()))
        .collect();
    Ok(Data_ { fields, rows })
}

pub fn read_file(path: &Path, sp: &Spec, fix_cols: &[String], o: &Opts) -> R<Data_> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut f = sp.format.as_str();
    if f.is_empty() {
        f = match ext.as_str() {
            "qvd" => "qvd",
            "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" => "ooxml",
            _ => "txt",
        };
    }
    match f {
        "qvd" => crate::qvd::read(path, o.env),
        "ooxml" | "biff" => read_excel(path, sp, o),
        _ => {
            let b = std::fs::read(path).ctx(E_FILE, format!("Reading {}", path.display()))?;
            let t = decode(&b, sp.charset.as_deref())?;
            if f == "fix" {
                read_fix(&t, sp, fix_cols, o)
            } else {
                read_text(&t, sp, o)
            }
        }
    }
}
