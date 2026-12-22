//! Reading and writing the QVD format: XML header, symbols, bit-packed index.
use crate::date::DateFmt;
use crate::env::NumEnv;
use crate::files::Data_;
use crate::state::{Row, Table};
use crate::value::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::rc::Rc;

pub struct Field {
    pub name: String,
    bit_offset: usize,
    bit_width: usize,
    bias: i64,
    count: usize,
    offset: usize,
    length: usize,
    kind: String,
    pattern: String,
    dec: String,
    thou: String,
}
pub struct Header {
    pub table: String,
    pub created: String,
    creator: String,
    pub records: usize,
    record_size: usize,
    offset: usize,
    pub fields: Vec<Field>,
    size: usize,
}

const CREATOR: &str = "loadcraft";
const END: &[u8] = b"</QvdTableHeader>";

pub fn read_header(p: &Path) -> R<Header> {
    let mut f = std::fs::File::open(p).ctx(E_FILE, format!("Reading {}", p.display()))?;
    let mut b = vec![];
    let mut chunk = vec![0; 1 << 16];
    loop {
        let n = f.read(&mut chunk).ctx(E_FILE, p.display())?;
        let from = b.len().saturating_sub(END.len());
        b.extend_from_slice(&chunk[..n]);
        if b[from..].windows(END.len()).any(|w| w == END) {
            return header(&b, p);
        }
        if n == 0 || b.len() > 1 << 26 {
            return err(E_FORMAT, format!("{} is not a QVD file", p.display()));
        }
    }
}

fn header(b: &[u8], p: &Path) -> R<Header> {
    let bad = |m: &str| QErr { code: E_FORMAT, msg: format!("Invalid QVD {}: {m}", p.display()) };
    let e = b.windows(END.len()).position(|w| w == END).ok_or_else(|| bad("missing header"))? + END.len();
    let xml = String::from_utf8_lossy(&b[..e]);
    let doc = roxmltree::Document::parse(xml.trim_start_matches('\u{feff}')).map_err(|x| bad(&x.to_string()))?;
    let root = doc.root_element();
    let txt = |n: roxmltree::Node, t: &str| {
        n.children().find(|c| c.has_tag_name(t)).and_then(|c| c.text()).unwrap_or("").trim().to_string()
    };
    // Untrimmed: a separator may be a space.
    let fmt = |n: roxmltree::Node, t: &str| {
        let nf = n.children().find(|c| c.has_tag_name("NumberFormat"));
        nf.and_then(|n| n.children().find(|c| c.has_tag_name(t))).and_then(|c| c.text()).unwrap_or("").to_string()
    };
    let int = |n: roxmltree::Node, t: &str| txt(n, t).parse::<i64>().unwrap_or(0);
    let us = |n: roxmltree::Node, t: &str| int(n, t).max(0) as usize;
    let mut size = e;
    while size < b.len() && matches!(b[size], b'\r' | b'\n') {
        size += 1;
    }
    if b.get(size) == Some(&0) {
        size += 1;
    }
    let fields = root
        .children()
        .find(|c| c.has_tag_name("Fields"))
        .ok_or_else(|| bad("no fields"))?
        .children()
        .filter(|c| c.has_tag_name("QvdFieldHeader"))
        .map(|f| Field {
            name: txt(f, "FieldName"),
            bit_offset: us(f, "BitOffset"),
            bit_width: us(f, "BitWidth"),
            bias: int(f, "Bias"),
            count: us(f, "NoOfSymbols"),
            offset: us(f, "Offset"),
            length: us(f, "Length"),
            kind: fmt(f, "Type").trim().to_string(),
            pattern: fmt(f, "Fmt"),
            dec: fmt(f, "Dec"),
            thou: fmt(f, "Thou"),
        })
        .collect();
    Ok(Header {
        table: txt(root, "TableName"),
        created: txt(root, "CreateUtcTime"),
        creator: txt(root, "CreatorDoc"),
        records: us(root, "NoOfRecords"),
        record_size: us(root, "RecordByteSize"),
        offset: us(root, "Offset"),
        fields,
        size,
    })
}

pub fn read(p: &Path, env: &NumEnv) -> R<Data_> {
    let b = std::fs::read(p).ctx(E_FILE, format!("Reading {}", p.display()))?;
    let h = header(&b, p)?;
    let bad = || QErr { code: E_FORMAT, msg: format!("Truncated or corrupt QVD: {}", p.display()) };
    let body = b.get(h.size..).ok_or_else(bad)?;
    let mut cols: Vec<Vec<Value>> = vec![];
    for f in &h.fields {
        let s = f.offset.checked_add(f.length).and_then(|e| body.get(f.offset..e)).ok_or_else(bad)?;
        let kind = match f.kind.as_str() {
            "DATE" => Kind::Date,
            "TIME" => Kind::Time,
            "TIMESTAMP" => Kind::Timestamp,
            "INTERVAL" => Kind::Interval,
            "MONEY" => Kind::Money,
            _ => Kind::Plain,
        };
        let own = kind != Kind::Plain && !f.pattern.trim().is_empty();
        let fmt = if own {
            Some(Rc::new(Fmt { kind, pattern: f.pattern.clone(), dec: f.dec.clone(), thou: f.thou.clone() }))
        } else {
            env.default_fmt(kind)
        };
        // Date(x, 'MM/YYYY') is exported as text: same choice when loadcraft reads its own file again.
        let kind = match kind {
            Kind::Date | Kind::Time | Kind::Timestamp if own && h.creator == CREATOR => DateFmt::new(&f.pattern).kind(),
            k => k,
        };
        let mut syms = Vec::with_capacity(f.count.min(s.len()));
        let mut i = 0;
        while i < s.len() && syms.len() < f.count {
            let t = s[i];
            i += 1;
            let n = match t {
                1 | 5 => {
                    let x = s.get(i..i + 4).ok_or_else(bad)?;
                    i += 4;
                    Some(i32::from_le_bytes(x.try_into().unwrap()) as f64)
                }
                2 | 6 => {
                    let x = s.get(i..i + 8).ok_or_else(bad)?;
                    i += 8;
                    Some(f64::from_le_bytes(x.try_into().unwrap()))
                }
                4 => None,
                _ => return Err(bad()),
            };
            let text = if t >= 4 {
                let e = s[i..].iter().position(|c| *c == 0).ok_or_else(bad)? + i;
                let x = String::from_utf8_lossy(&s[i..e]).into_owned();
                i = e + 1;
                Some(x)
            } else {
                None
            };
            syms.push(match (n, text) {
                (Some(n), Some(t)) => Value::formatted(n, t, kind, fmt.clone()),
                (None, Some(t)) => Value::str(t),
                // No stored text: format of the header, otherwise the script's default one.
                (Some(n), None) => match &fmt {
                    Some(x) if own || x.kind != Kind::Money => Value::formatted(n, env.apply(n, x), kind, fmt.clone()),
                    _ => Value::num(n),
                },
                _ => Value::Null,
            });
        }
        cols.push(syms);
    }
    let need = h.record_size.checked_mul(h.records).and_then(|n| n.checked_add(h.offset)).ok_or_else(bad)?;
    if h.fields.iter().any(|f| f.bit_width > 32 || f.bit_offset + f.bit_width > h.record_size * 8) || need > body.len() {
        return Err(bad());
    }
    let mut rows = Vec::with_capacity(h.records);
    for r in 0..h.records {
        let st = h.offset + r * h.record_size;
        let rec = &body[st..st + h.record_size];
        let mut row: Row = Vec::with_capacity(cols.len());
        for (f, syms) in h.fields.iter().zip(&cols) {
            let (first, sh) = (f.bit_offset / 8, f.bit_offset % 8);
            let mut v = 0u64;
            for (k, x) in rec[first..].iter().take((sh + f.bit_width).div_ceil(8)).enumerate() {
                v |= (*x as u64) << (8 * k);
            }
            let ix = ((v >> sh) & ((1u64 << f.bit_width) - 1)) as i64 + f.bias;
            row.push(usize::try_from(ix).ok().and_then(|i| syms.get(i)).cloned().unwrap_or(Value::Null));
        }
        rows.push(row);
    }
    Ok(Data_ { fields: h.fields.into_iter().map(|f| f.name).collect(), rows })
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// `<Type>`, `<Fmt>`, `<Dec>` and `<Thou>` of a field.
///
/// Qlik applies this format to the whole field and ignores the texts of the symbols: it is declared only if it
/// gives back each of them. Otherwise UNKNOWN, which displays the stored texts.
fn number_format<'a>(col: impl Iterator<Item = &'a Value>, syms: &[&Value], env: &NumEnv) -> (&'static str, String, String, String) {
    let unknown = ("UNKNOWN", String::new(), String::new(), String::new());
    if syms.is_empty() {
        return unknown;
    }
    if syms.iter().all(|v| matches!(v, Value::Num(n) if is_int(*n))) {
        // As written by QlikView for Year()
        return ("INTEGER", "###0".into(), ".".into(), String::new());
    }
    let mut fmt: Option<&Rc<Fmt>> = None;
    for v in col {
        match (v, fmt) {
            (Value::Null, _) => {}
            (Value::Dual(d), _) if d.fmt.is_none() => return unknown,
            (Value::Dual(d), None) => fmt = d.fmt.as_ref(),
            (Value::Dual(d), Some(f)) if d.fmt.as_ref().is_some_and(|x| Rc::ptr_eq(x, f) || x == f) => {}
            _ => return unknown,
        }
    }
    let Some(f) = fmt else { return unknown };
    let ty = match f.kind {
        Kind::Date => "DATE",
        Kind::Time => "TIME",
        Kind::Timestamp => "TIMESTAMP",
        Kind::Interval => "INTERVAL",
        Kind::Money => "MONEY",
        Kind::Plain => return unknown,
    };
    let faithful = syms.iter().all(|v| v.raw_num().is_some_and(|n| env.apply(n, f) == v.text()));
    if !faithful || f.pattern.trim().is_empty() || [&f.pattern, &f.dec, &f.thou].iter().any(|s| s.contains(char::is_control)) {
        return unknown;
    }
    (ty, esc(&f.pattern), esc(&f.dec), esc(&f.thou))
}

fn is_int(x: f64) -> bool {
    x.fract() == 0.0 && x.abs() <= i32::MAX as f64
}

pub fn write(p: &Path, t: &Table, env: &NumEnv) -> R<()> {
    let n = t.rows.len();
    let mut symbols: Vec<u8> = vec![];
    let mut index: Vec<Vec<u64>> = vec![];
    let mut fx = String::new();
    let mut bit = 0usize;
    for (c, name) in t.fields.iter().enumerate() {
        let mut dict: HashMap<(Key, String), u64> = HashMap::new();
        let start = symbols.len();
        let mut ids = Vec::with_capacity(n);
        let mut syms: Vec<&Value> = vec![];
        let mut nulls = false;
        for r in t.rows.iter() {
            let v = &r[c];
            if v.is_null() {
                nulls = true;
                ids.push(None);
                continue;
            }
            let next = dict.len() as u64;
            let id = *dict.entry((v.key(), v.text())).or_insert_with(|| {
                let (num, text) = match v {
                    Value::Num(x) => (Some(*x), None),
                    Value::Dual(d) => (Some(d.n), Some(d.text.as_str())),
                    Value::Str(s) => (None, Some(&**s)),
                    Value::Null => unreachable!(),
                };
                syms.push(v);
                match num {
                    Some(x) if is_int(x) => {
                        symbols.push(if text.is_some() { 5 } else { 1 });
                        symbols.extend((x as i32).to_le_bytes());
                    }
                    Some(x) => {
                        symbols.push(if text.is_some() { 6 } else { 2 });
                        symbols.extend(x.to_le_bytes());
                    }
                    None => symbols.push(4),
                }
                if let Some(s) = text {
                    symbols.extend(s.bytes().filter(|b| *b != 0));
                    symbols.push(0);
                }
                next
            });
            ids.push(Some(id));
        }
        // Bias of -2 when there are NULLs: index 0 then means NULL.
        let bias: i64 = if nulls { -2 } else { 0 };
        let col: Vec<u64> = ids.iter().map(|i| i.map_or(0, |i| i + (-bias) as u64)).collect();
        let max = col.iter().max().copied().unwrap_or(0);
        let width = (64 - max.leading_zeros()) as usize;
        let (kind, pattern, dec, thou) = number_format(t.rows.iter().map(|r| &r[c]), &syms, env);
        fx += &format!(
            "    <QvdFieldHeader>\r\n      <FieldName>{}</FieldName>\r\n      <BitOffset>{bit}</BitOffset>\r\n      <BitWidth>{width}</BitWidth>\r\n      <Bias>{bias}</Bias>\r\n      <NumberFormat>\r\n        <Type>{kind}</Type>\r\n        <nDec>0</nDec>\r\n        <UseThou>0</UseThou>\r\n        <Fmt>{pattern}</Fmt>\r\n        <Dec>{dec}</Dec>\r\n        <Thou>{thou}</Thou>\r\n      </NumberFormat>\r\n      <NoOfSymbols>{}</NoOfSymbols>\r\n      <Offset>{start}</Offset>\r\n      <Length>{}</Length>\r\n      <Comment></Comment>\r\n      <Tags></Tags>\r\n    </QvdFieldHeader>\r\n",
            esc(name), dict.len(), symbols.len() - start
        );
        bit += width;
        index.push(col);
    }
    let rec = bit.div_ceil(8).max(1);
    let widths: Vec<usize> = index.iter().map(|c| (64 - c.iter().max().copied().unwrap_or(0).leading_zeros()) as usize).collect();
    let mut ix = vec![0u8; rec * n];
    for r in 0..n {
        let mut pos = 0;
        for (c, w) in index.iter().zip(&widths) {
            for k in 0..*w {
                if c[r] >> k & 1 == 1 {
                    ix[r * rec + (pos + k) / 8] |= 1 << ((pos + k) % 8);
                }
            }
            pos += w;
        }
    }
    let head = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n<QvdTableHeader>\r\n  <QvBuildNo>50000</QvBuildNo>\r\n  <CreatorDoc>{CREATOR}</CreatorDoc>\r\n  <CreateUtcTime>{}</CreateUtcTime>\r\n  <SourceCreateUtcTime></SourceCreateUtcTime>\r\n  <SourceFileUtcTime></SourceFileUtcTime>\r\n  <SourceFileSize>-1</SourceFileSize>\r\n  <StaleUtcTime></StaleUtcTime>\r\n  <TableName>{}</TableName>\r\n  <Fields>\r\n{fx}  </Fields>\r\n  <Compression></Compression>\r\n  <RecordByteSize>{rec}</RecordByteSize>\r\n  <NoOfRecords>{n}</NoOfRecords>\r\n  <Offset>{}</Offset>\r\n  <Length>{}</Length>\r\n  <Lineage></Lineage>\r\n  <Comment></Comment>\r\n</QvdTableHeader>\r\n\0",
        chrono::Utc::now().format("%Y-%m-%d %H:%M:%S"), esc(&t.name), symbols.len(), ix.len()
    );
    let mut f = std::fs::File::create(p).ctx(E_FILE, format!("Writing {}", p.display()))?;
    for part in [head.as_bytes(), &symbols, &ix] {
        f.write_all(part).ctx(E_FILE, format!("Writing {}", p.display()))?;
    }
    Ok(())
}
