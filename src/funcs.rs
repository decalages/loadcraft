//! Script function library.
use crate::agg;
use crate::date::{self, DateFmt};
use crate::env::{format_number, parse_number};
use crate::eval::{compare, eval, eval_text, wild, Ctx};
use crate::expr::Expr;
use crate::value::*;
use sha2::{Digest, Sha256};
use std::rc::Rc;

const KNOWN: &str = " \
if alt class coalesce match mixmatch wildmatch pick isnull isnum istext emptyisnull null true false \
recno rowno iterno autonumber autonumberhash128 autonumberhash256 peek previous exists lookup fieldvalue fieldindex fieldvaluecount \
applymap mapsubstring subfield \
year month day week weekday weekyear hour minute second makedate maketime makeweekdate addmonths addyears age today now localtime \
utc gmt timezone reloadtime converttolocaltime yearstart yearend yearname quarterstart quarterend quartername monthstart monthend monthname \
monthsstart monthsend monthsname weekstart weekend weekname lunarweekstart lunarweekend lunarweekname daystart dayend dayname \
inyear inyeartodate inquarter inquartertodate inmonth inmonthtodate inmonths inmonthstodate inweek inweektodate inlunarweek \
inlunarweektodate inday indaytotime yeartodate networkdays firstworkdate lastworkdate setdateyear setdateyearmonth \
daynumberofyear daynumberofquarter \
date time timestamp interval num money dual text date# time# timestamp# interval# num# money# \
len left right mid upper lower capitalize trim ltrim rtrim repeat replace purgechar keepchar substringcount index findoneof \
textbetween chr ord evaluate hash128 hash160 hash256 levenshteindist \
ceil floor round frac fabs sign div mod fmod even odd fact combin permut bitcount exp log log10 sqr sqrt pow \
sin cos tan asin acos atan atan2 sinh cosh tanh pi e rand \
rangesum rangeavg rangemin rangemax rangecount rangeonly rangemode rangestdev rangenullcount rangenumericcount rangetextcount \
rangeminstring rangemaxstring rangemissingcount rangefractile rangecorrel rangeskew rangekurtosis rangenpv rangeirr \
fv nper pmt pv rate \
filename filebasename filedir fileextension filepath filesize filetime qvdcreatetime qvdnooffields qvdnoofrecords qvdfieldname \
qvdtablename connectstring getfolderpath \
nooftables nooffields noofrows tablename tablenumber fieldname fieldnumber \
osuser computername documentname documentpath documenttitle engineversion productversion qlikviewversion rgb argb ";

pub fn known(n: &str) -> bool {
    agg::is_agg(n) || KNOWN.contains(&format!(" {n} "))
}

/// Start and (exclusive) end of the `n`-month period containing day `d`.
fn period(d: i64, n: i64, shift: i64, first: i64) -> (i64, i64) {
    let (y, m, _) = date::civil(d);
    let seg = (y * 12 + m - first).div_euclid(n) + shift;
    let s = seg * n + first - 1;
    let at = |k: i64| date::month_start(k.div_euclid(12), k.rem_euclid(12) + 1);
    (at(s), at(s + n))
}
fn week_start(d: i64, fwd: i64) -> i64 {
    d - (date::weekday(d) - fwd).rem_euclid(7)
}
/// (week year, number)
fn week_no(d: i64, fwd: i64, broken: bool, refday: i64) -> (i64, i64) {
    let (y, _, _) = date::civil(d);
    if broken {
        let j1 = date::serial(y, 1, 1);
        return (y, (week_start(d, fwd) - week_start(j1, fwd)) / 7 + 1);
    }
    let w1 = |y: i64| week_start(date::serial(y, 1, refday), fwd);
    let yy = if d < w1(y) {
        y - 1
    } else if d >= w1(y + 1) {
        y + 1
    } else {
        y
    };
    (yy, (d - w1(yy)) / 7 + 1)
}
const LAST_MS: f64 = 1.0 / date::DAY_MS as f64;

fn add_months(n: f64, k: i64, from_end: bool) -> f64 {
    let d = n.floor() as i64;
    let (y, m, dd) = date::civil(d);
    let t = y * 12 + m - 1 + k;
    let (ny, nm) = (t.div_euclid(12), t.rem_euclid(12) + 1);
    let dim = date::days_in_month(ny, nm);
    let nd = if from_end { (dim - (date::days_in_month(y, m) - dd)).max(1) } else { dd.min(dim) };
    date::serial(ny, nm, nd) as f64 + n.fract()
}

fn hash(args: &[Value], len: usize) -> String {
    const AL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut h = Sha256::new();
    for a in args {
        h.update(a.text().as_bytes());
        h.update([0]);
    }
    let d = h.finalize();
    let (mut acc, mut bits, mut out) = (0u32, 0, String::new());
    for b in d.iter().chain(std::iter::once(&0u8)) {
        acc = acc << 8 | *b as u32;
        bits += 8;
        while bits >= 6 && out.len() < len {
            bits -= 6;
            out.push(AL[(acc >> bits & 63) as usize] as char);
        }
        acc &= 0xff;
    }
    out
}

fn autonumber(c: &Ctx, key: Key, id: String) -> Value {
    let mut a = c.st.autonum.borrow_mut();
    let m = a.entry(id).or_default();
    let n = m.len() + 1;
    Value::num(*m.entry(key).or_insert(n) as f64)
}

pub fn split_field(s: &str, d: &str) -> Vec<String> {
    if d.is_empty() {
        s.chars().map(|c| c.to_string()).collect()
    } else {
        s.split(d).map(|x| x.to_string()).collect()
    }
}

fn column_of<'a>(c: &'a Ctx, f: &str, t: Option<&str>) -> Option<(&'a crate::state::Table, usize)> {
    match t {
        Some(t) => c.st.table(t).and_then(|t| Some((t, t.col(f)?))),
        None => c.st.tables.iter().rev().find_map(|t| Some((t, t.col(f)?))),
    }
}
/// Distinct values of a field across all tables, in load order.
pub fn field_values(st: &crate::state::State, f: &str) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for t in &st.tables {
        if let Some(i) = t.col(f) {
            for r in t.rows.iter() {
                if !r[i].is_null() && seen.insert(r[i].key()) {
                    out.push(r[i].clone());
                }
            }
        }
    }
    out
}

pub fn call(name: &str, ex: &[Expr], id: usize, c: &Ctx) -> R<Value> {
    let st = c.st;
    let env = &st.env;
    let need = |n: usize| -> R<()> {
        if ex.len() < n {
            err(E_SYNTAX, format!("{name}() expects at least {n} argument(s)"))
        } else {
            Ok(())
        }
    };
    // Lazily evaluated or context-dependent functions
    match name {
        "if" => {
            need(2)?;
            return if env.truth(&eval(&ex[0], c)?) {
                eval(&ex[1], c)
            } else {
                ex.get(2).map_or(Ok(Value::Null), |e| eval(e, c))
            };
        }
        "coalesce" | "alt" => {
            for (i, e) in ex.iter().enumerate() {
                let v = eval(e, c)?;
                let ok = if name == "alt" { i + 1 == ex.len() || env.num(&v).is_some() } else { !v.is_null() };
                if ok {
                    return Ok(v);
                }
            }
            return Ok(Value::Null);
        }
        "pick" => {
            need(1)?;
            let n = env.num(&eval(&ex[0], c)?).unwrap_or(0.0);
            return if n >= 1.0 && (n as usize) < ex.len() { eval(&ex[n as usize], c) } else { Ok(Value::Null) };
        }
        "previous" => {
            need(1)?;
            let depth = c.prev_depth.get();
            let k = {
                let kept = c.kept.borrow();
                match kept.len().checked_sub(1 + depth) {
                    Some(i) => kept[i],
                    None => return Ok(Value::Null),
                }
            };
            let save = c.cur.get();
            c.cur.set(k);
            c.prev_depth.set(depth + 1);
            let v = eval(&ex[0], c);
            c.prev_depth.set(depth);
            c.cur.set(save);
            return v;
        }
        "subfield" => {
            if let Some(v) = c.sub.borrow().get(&id) {
                return Ok(v.clone());
            }
        }
        _ => {}
    }
    let mut a = Vec::with_capacity(ex.len());
    for e in ex {
        a.push(eval(e, c)?);
    }
    let null = Value::Null;
    let v = |i: usize| a.get(i).unwrap_or(&null);
    let nopt = |i: usize| a.get(i).and_then(|x| env.num(x));
    let int = |i: usize, d: i64| nopt(i).map_or(d, |n| n.floor() as i64);
    let txt = |i: usize| a.get(i).map(|x| x.text()).unwrap_or_default();
    let has = |i: usize| a.get(i).is_some_and(|x| !x.is_null());
    macro_rules! n {
        ($i:expr) => {
            match nopt($i) {
                Some(x) => x,
                None => return Ok(Value::Null),
            }
        };
    }
    macro_rules! s {
        ($i:expr) => {
            match v($i) {
                Value::Null => return Ok(Value::Null),
                x => x.text(),
            }
        };
    }
    // The result of a text extraction keeps its numeric interpretation, if any.
    let st_out = |x: &str| env.interpret(x);
    let m1 = |f: fn(f64) -> f64| nopt(0).map_or(Value::Null, |x| Value::num(f(x)));

    Ok(match name {
        // --- Conditions and logic
        "class" => {
            let (x, w) = (n!(0), n!(1));
            let lab = if has(2) { txt(2) } else { "x".into() };
            let off = nopt(3).unwrap_or(0.0);
            let lo = tidy(((x - off) / w).floor() * w + off);
            Value::dual(lo, format!("{} <= {lab} < {}", num_text(lo), num_text(tidy(lo + w))), Kind::Plain)
        }
        "match" | "mixmatch" | "wildmatch" => {
            if a.is_empty() || a[0].is_null() {
                return Ok(Value::num(0.0));
            }
            let t = a[0].text();
            let tl = t.to_lowercase();
            for (i, p) in a.iter().enumerate().skip(1) {
                if p.is_null() {
                    continue;
                }
                let hit = match name {
                    "match" => compare(&a[0], p, c).is_eq(),
                    "mixmatch" => p.text().to_lowercase() == tl || compare(&a[0], p, c).is_eq(),
                    _ => wild(&t, &p.text()),
                };
                if hit {
                    return Ok(Value::num(i as f64));
                }
            }
            Value::num(0.0)
        }
        "isnull" => Value::bool(v(0).is_null()),
        "isnum" => Value::bool(nopt(0).is_some()),
        "istext" => Value::bool(has(0) && nopt(0).is_none()),
        "emptyisnull" => {
            if txt(0).is_empty() {
                Value::Null
            } else {
                v(0).clone()
            }
        }
        "null" => Value::Null,
        "true" => Value::bool(true),
        "false" => Value::bool(false),

        // --- Counters and inter-record access
        "recno" => Value::num(c.cur.get() as f64 + 1.0),
        "rowno" if !c.top => Value::num(0.0),
        "rowno" => Value::num((c.row_base + c.out.borrow().len()) as f64 + 1.0),
        "iterno" => Value::num(c.iter.get() as f64),
        "autonumber" => autonumber(c, v(0).key(), txt(1)),
        "autonumberhash128" | "autonumberhash256" => autonumber(c, Key::Str(hash(&a, 43).into()), name.into()),
        "peek" => {
            need(1)?;
            let (f, row) = (txt(0), int(1, -1));
            let at = |len: usize| if row < 0 { len as i64 + row } else { row };
            let get = |rows: &[Vec<Value>], col: usize| {
                usize::try_from(at(rows.len())).ok().and_then(|i| rows.get(i)).map_or(Value::Null, |r| r[col].clone())
            };
            if !has(2) {
                if let Some(k) = c.out_fields.iter().position(|x| *x == f) {
                    return Ok(get(&c.out.borrow(), k));
                }
            }
            let t = txt(2);
            if has(2) {
                st.table_or_err(&t)?;
            }
            match column_of(c, &f, has(2).then_some(t.as_str())) {
                Some((t, k)) => get(&t.rows, k),
                None => Value::Null,
            }
        }
        "exists" => {
            let sets = c.exists.borrow();
            let k = v(1).key();
            match sets.get(&txt(0)) {
                Some(s) => Value::bool(k != Key::Null && s.contains(&k)),
                None => Value::bool(k != Key::Null && field_values(st, &txt(0)).iter().any(|x| x.key() == k)),
            }
        }
        "lookup" => {
            need(3)?;
            let t = txt(3);
            let t = if has(3) {
                st.table_or_err(&t)?
            } else {
                match column_of(c, &txt(1), None) {
                    Some(x) => x.0,
                    None => return Ok(Value::Null),
                }
            };
            let (Some(r), Some(m)) = (t.col(&txt(0)), t.col(&txt(1))) else { return Ok(Value::Null) };
            let k = v(2).key();
            t.rows.iter().find(|x| x[m].key() == k).map_or(Value::Null, |x| x[r].clone())
        }
        "fieldvalue" => {
            let i = int(1, 0);
            if i < 1 {
                return Ok(Value::Null);
            }
            field_values(st, &txt(0)).get(i as usize - 1).cloned().unwrap_or(Value::Null)
        }
        "fieldindex" => {
            let k = v(1).key();
            Value::num(field_values(st, &txt(0)).iter().position(|x| x.key() == k).map_or(0.0, |i| i as f64 + 1.0))
        }
        "fieldvaluecount" => Value::num(field_values(st, &txt(0)).len() as f64),
        "applymap" => {
            need(2)?;
            let m = st
                .maps
                .get(&txt(0))
                .ok_or_else(|| QErr { code: E_TABLE, msg: format!("Mapping table not found: “{}”", txt(0)) })?;
            match m.map.get(&v(1).key()) {
                Some(x) => x.clone(),
                None => a.get(2).unwrap_or(v(1)).clone(),
            }
        }
        "mapsubstring" => {
            need(2)?;
            let m = st
                .maps
                .get(&txt(0))
                .ok_or_else(|| QErr { code: E_TABLE, msg: format!("Mapping table not found: “{}”", txt(0)) })?;
            let src = s!(1);
            let (mut out, mut i) = (String::new(), 0);
            while i < src.len() {
                if let Some((k, val)) = m.list.iter().find(|(k, _)| !k.is_empty() && src[i..].starts_with(k.as_str())) {
                    out += &val.text();
                    i += k.len();
                } else {
                    let ch = src[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                }
            }
            st_out(&out)
        }
        "subfield" => {
            need(2)?;
            let src = s!(0);
            let p = split_field(&src, &txt(1));
            let k = int(2, 1);
            let i = if k > 0 { k - 1 } else { p.len() as i64 + k };
            if i < 0 || k == 0 {
                return Ok(Value::Null);
            }
            p.get(i as usize).map_or(Value::Null, |x| st_out(x))
        }

        // --- Dates
        "year" => Value::num(date::civil(date::split(n!(0)).0).0 as f64),
        "month" => {
            let m = date::civil(date::split(n!(0)).0).1;
            Value::dual(m as f64, env.names.months.get(m as usize - 1).cloned().unwrap_or_default(), Kind::Plain)
        }
        "day" => Value::num(date::civil(date::split(n!(0)).0).2 as f64),
        "week" | "weekyear" => {
            let d = date::split(n!(0)).0;
            let w = week_no(
                d,
                int(1, env.first_week_day),
                nopt(2).map_or(env.broken_weeks, |x| x != 0.0),
                int(3, env.reference_day).clamp(1, 7),
            );
            Value::num(if name == "week" { w.1 } else { w.0 } as f64)
        }
        "weekday" => {
            let wd = date::weekday(date::split(n!(0)).0);
            let k = (wd - int(1, env.first_week_day)).rem_euclid(7);
            Value::dual(k as f64, env.names.days.get(wd as usize).cloned().unwrap_or_default(), Kind::Plain)
        }
        "hour" => Value::num((date::split(n!(0)).1 / 3_600_000) as f64),
        "minute" => Value::num((date::split(n!(0)).1 / 60_000 % 60) as f64),
        "second" => Value::num((date::split(n!(0)).1 / 1000 % 60) as f64),
        "makedate" => {
            let (y, m, d) = (n!(0) as i64, int(1, 1), int(2, 1));
            if !(1..=12).contains(&m) || d < 1 || d > date::days_in_month(y, m) {
                return Ok(Value::Null);
            }
            env.fmt_date(date::serial(y, m, d) as f64)
        }
        "maketime" => {
            let (h, m, s) = (n!(0), nopt(1).unwrap_or(0.0), nopt(2).unwrap_or(0.0));
            if !(0.0..24.0).contains(&h) || !(0.0..60.0).contains(&m) || !(0.0..60.0).contains(&s) {
                return Ok(Value::Null);
            }
            let x = (h * 3600.0 + m * 60.0 + s) / 86400.0;
            env.fmt_time(x)
        }
        "makeweekdate" => {
            let y = n!(0) as i64;
            let fwd = int(3, env.first_week_day);
            let w1 = if nopt(4).map_or(env.broken_weeks, |x| x != 0.0) {
                week_start(date::serial(y, 1, 1), fwd)
            } else {
                week_start(date::serial(y, 1, int(5, env.reference_day).clamp(1, 7)), fwd)
            };
            env.fmt_date((w1 + (int(1, 1) - 1) * 7 + int(2, 0)) as f64)
        }
        "addmonths" => {
            let x = add_months(n!(0), n!(1) as i64, int(2, 0) == 1);
            if x.fract() == 0.0 { env.fmt_date(x) } else { env.fmt_ts(x) }
        }
        "addyears" => {
            let x = add_months(n!(0), n!(1) as i64 * 12, false);
            if x.fract() == 0.0 { env.fmt_date(x) } else { env.fmt_ts(x) }
        }
        "age" => {
            let (t, b) = (date::civil(n!(0).floor() as i64), date::civil(n!(1).floor() as i64));
            Value::num((t.0 - b.0 - if (t.1, t.2) < (b.1, b.2) { 1 } else { 0 }) as f64)
        }
        "today" => env.fmt_date(date::now_local().floor()),
        "now" | "localtime" => env.fmt_ts(date::now_local()),
        "reloadtime" => env.fmt_ts(st.start),
        "utc" | "gmt" => env.fmt_ts(date::from_naive(chrono::Utc::now().naive_utc())),
        "timezone" => Value::str(format!("GMT{}", chrono::Local::now().format("%:z"))),
        "converttolocaltime" => {
            let (x, place) = (n!(0), s!(1));
            let p = place.trim();
            let up = p.to_uppercase();
            let off = if let Some(r) = up.strip_prefix("GMT").or(up.strip_prefix("UTC")) {
                let r = r.trim();
                if r.is_empty() {
                    0.0
                } else {
                    let (sg, r) = if let Some(r) = r.strip_prefix('-') { (-1.0, r) } else { (1.0, r.trim_start_matches('+')) };
                    let (h, m) = r.split_once(':').unwrap_or((r, "0"));
                    match (h.parse::<f64>(), m.parse::<f64>()) {
                        (Ok(h), Ok(m)) => sg * (h * 60.0 + m) / 1440.0,
                        _ => return Ok(Value::Null),
                    }
                }
            } else {
                use chrono::{Offset, TimeZone};
                let key = p.replace(' ', "_").to_lowercase();
                let Some(tz) = chrono_tz::TZ_VARIANTS.iter().find(|t| {
                    let n = t.name().to_lowercase();
                    n == key || n.rsplit('/').next() == Some(key.as_str())
                }) else {
                    return Ok(Value::Null);
                };
                let secs = ((x - 25569.0) * 86400.0).round() as i64;
                let Some(u) = chrono::DateTime::from_timestamp(secs, 0) else { return Ok(Value::Null) };
                let mut o = tz.offset_from_utc_datetime(&u.naive_utc()).fix().local_minus_utc() as f64;
                if env.truth(v(2)) {
                    // Ignore daylight saving time: standard offset of January or July, whichever is smaller.
                    let y = date::civil(x.floor() as i64).0 as i32;
                    for m in [1, 7] {
                        let d = chrono::NaiveDate::from_ymd_opt(y, m, 1).unwrap().and_hms_opt(0, 0, 0).unwrap();
                        o = o.min(tz.offset_from_utc_datetime(&d).fix().local_minus_utc() as f64);
                    }
                }
                o / 86400.0
            };
            env.fmt_ts(x + off)
        }
        "setdateyear" | "setdateyearmonth" => {
            let x = n!(0);
            let (_, m, d) = date::civil(x.floor() as i64);
            let y = n!(1) as i64;
            let m = if name == "setdateyearmonth" { n!(2) as i64 } else { m };
            if !(1..=12).contains(&m) {
                return Ok(Value::Null);
            }
            let r = date::serial(y, m, d.min(date::days_in_month(y, m))) as f64 + x.fract();
            if r.fract() == 0.0 { env.fmt_date(r) } else { env.fmt_ts(r) }
        }
        "daynumberofyear" | "daynumberofquarter" => {
            // Qlik always numbers days as in a 366-day year.
            let (_, m, d) = date::civil(n!(0).floor() as i64);
            let first = int(1, 1);
            let span = if name == "daynumberofyear" { 12 } else { 3 };
            let k = (m - first).rem_euclid(span);
            let days: i64 = (0..k)
                .map(|i| [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][((m - 1 - k + i).rem_euclid(12)) as usize])
                .sum();
            Value::num((days + d) as f64)
        }
        "yearstart" | "yearend" | "yearname" | "quarterstart" | "quarterend" | "quartername" | "monthstart"
        | "monthend" | "monthname" | "monthsstart" | "monthsend" | "monthsname" => {
            let multi = name.starts_with("months") && name != "monthstart";
            let o = multi as usize;
            let size = if multi {
                n!(0) as i64
            } else if name.starts_with('y') {
                12
            } else if name.starts_with('q') {
                3
            } else {
                1
            };
            if size < 1 {
                return Ok(Value::Null);
            }
            let first = int(o + 2, 1);
            let (s, e) = period(date::split(n!(o)).0, size, int(o + 1, 0), first);
            if name.ends_with("start") {
                env.fmt_date(s as f64)
            } else if name.ends_with("end") {
                env.fmt_date(e as f64 - LAST_MS)
            } else {
                let (y, m, _) = date::civil(s);
                let (y2, m2, _) = date::civil(e - 1);
                let mn = |m: i64| env.names.months.get(m as usize - 1).cloned().unwrap_or_default();
                let t = match size {
                    12 if y == y2 => format!("{y}"),
                    12 => format!("{y}-{y2}"),
                    1 => format!("{} {y}", mn(m)),
                    _ => format!("{}-{} {y2}", mn(m), mn(m2)),
                };
                Value::dual(s as f64, t, Kind::Plain)
            }
        }
        "weekstart" | "weekend" | "weekname" => {
            let fwd = int(2, env.first_week_day);
            let s = week_start(date::split(n!(0)).0, fwd) + 7 * int(1, 0);
            match name {
                "weekstart" => env.fmt_date(s as f64),
                "weekend" => env.fmt_date((s + 7) as f64 - LAST_MS),
                _ => {
                    let broken = nopt(3).map_or(env.broken_weeks, |x| x != 0.0);
                    let d = if broken { date::split(n!(0)).0 + 7 * int(1, 0) } else { s };
                    let (y, w) = week_no(d, fwd, broken, int(4, env.reference_day).clamp(1, 7));
                    Value::dual(s as f64, format!("{y}/{w:02}"), Kind::Plain)
                }
            }
        }
        "lunarweekstart" | "lunarweekend" | "lunarweekname" => {
            let d = date::split(n!(0)).0;
            let (y, _, _) = date::civil(d);
            let j1 = date::serial(y, 1, 1) + int(2, 0);
            let s = j1 + (d - j1).div_euclid(7) * 7 + 7 * int(1, 0);
            match name {
                "lunarweekstart" => env.fmt_date(s as f64),
                "lunarweekend" => env.fmt_date((s + 7) as f64 - LAST_MS),
                _ => {
                    let (y, _, _) = date::civil(s);
                    let w = (s - date::serial(y, 1, 1)) / 7 + 1;
                    Value::dual(s as f64, format!("{y}/{w:02}"), Kind::Plain)
                }
            }
        }
        "daystart" | "dayend" | "dayname" => {
            let off = nopt(2).unwrap_or(0.0);
            let s = (n!(0) - off).floor() + int(1, 0) as f64 + off;
            match name {
                "daystart" => env.fmt_ts(s),
                "dayend" => env.fmt_ts(s + 1.0 - LAST_MS),
                _ => env.fmt_date(s),
            }
        }
        "inyear" | "inyeartodate" | "inquarter" | "inquartertodate" | "inmonth" | "inmonthtodate" | "inmonths"
        | "inmonthstodate" => {
            let multi = name.starts_with("inmonths");
            let o = multi as usize;
            let size = if multi {
                n!(0) as i64
            } else if name.starts_with("inyear") {
                12
            } else if name.starts_with("inq") {
                3
            } else {
                1
            };
            if size < 1 {
                return Ok(Value::Null);
            }
            let (ts, base, shift) = (n!(o), n!(o + 1), int(o + 2, 0));
            let (s, e) = period(base.floor() as i64, size, shift, int(o + 3, 1));
            let mut end = e as f64;
            if name.ends_with("todate") {
                end = end.min(add_months(base.floor(), shift * size, false) + 1.0);
            }
            Value::bool(ts >= s as f64 && ts < end)
        }
        "inweek" | "inweektodate" | "inlunarweek" | "inlunarweektodate" => {
            let (ts, base, shift) = (n!(0), n!(1), int(2, 0));
            let b = base.floor() as i64;
            let s = if name.starts_with("inlunar") {
                let j1 = date::serial(date::civil(b).0, 1, 1) + int(3, 0);
                j1 + (b - j1).div_euclid(7) * 7
            } else {
                week_start(b, int(3, env.first_week_day))
            } + 7 * shift;
            let e = if name.ends_with("todate") { b + 7 * shift + 1 } else { s + 7 };
            Value::bool(ts >= s as f64 && ts < e as f64)
        }
        "inday" | "indaytotime" => {
            let (ts, base, shift, off) = (n!(0), n!(1), int(2, 0) as f64, nopt(3).unwrap_or(0.0));
            let s = (base - off).floor() + shift + off;
            let ok = if name == "inday" { ts >= s && ts < s + 1.0 } else { ts >= s && ts <= base + shift };
            Value::bool(ok)
        }
        "yeartodate" => {
            let ts = n!(0);
            let today = nopt(3).unwrap_or(st.start).floor();
            let (off, first) = (int(1, 0), int(2, 1));
            let (s, _) = period(today as i64, 12, off, first);
            let end = add_months(today, off * 12, false) + 1.0;
            Value::bool(ts >= s as f64 && ts < end)
        }
        "networkdays" | "firstworkdate" | "lastworkdate" => {
            let hol: Vec<i64> = (2..a.len()).filter_map(nopt).map(|x| x.floor() as i64).collect();
            let work = |d: i64| date::weekday(d) < 5 && !hol.contains(&d);
            let s = n!(0).floor() as i64;
            if name == "networkdays" {
                let e = n!(1).floor() as i64;
                return Ok(Value::num((s..=e).filter(|d| work(*d)).count() as f64));
            }
            let mut left = n!(1) as i64;
            if left < 1 {
                return Ok(Value::Null);
            }
            let step = if name == "lastworkdate" { 1 } else { -1 };
            let mut d = s;
            loop {
                if work(d) {
                    left -= 1;
                    if left == 0 {
                        break;
                    }
                }
                d += step;
            }
            env.fmt_date(d as f64)
        }

        // --- Formatting
        "date" | "time" | "timestamp" => {
            let x = n!(0);
            let own = has(1).then(|| DateFmt::new(&txt(1)));
            match (&own, name) {
                (Some(f), _) => Value::formatted(x, f.format(x, &env.names), f.kind(), Some(own_fmt(name, f, txt(1)))),
                (_, "date") => env.fmt_date(x),
                (_, "time") => env.fmt_time(x),
                _ => env.fmt_ts(x),
            }
        }
        "interval" => {
            let x = n!(0);
            if !has(1) {
                return Ok(env.fmt_interval(x));
            }
            let f = DateFmt::new(&txt(1));
            Value::formatted(x, f.format_interval(x, &env.names), Kind::Interval, Some(Fmt::new(Kind::Interval, txt(1))))
        }
        "num" => {
            let x = n!(0);
            if !has(1) {
                return Ok(Value::num(x));
            }
            let d = if has(2) { txt(2) } else { env.dec.clone() };
            let t = if a.len() > 3 { txt(3) } else { env.thou.clone() };
            Value::dual(x, format_number(x, &txt(1), &d, &t), Kind::Plain)
        }
        "money" => {
            let x = n!(0);
            let f = if has(1) { txt(1) } else { env.money_fmt.clone() };
            let d = if has(2) { txt(2) } else { env.mdec.clone() };
            let t = if a.len() > 3 { txt(3) } else { env.mthou.clone() };
            let text = format_number(x, &f, &d, &t);
            Value::formatted(x, text, Kind::Money, Some(Rc::new(Fmt { kind: Kind::Money, pattern: f, dec: d, thou: t })))
        }
        "dual" => match nopt(1) {
            Some(x) => Value::dual(x, txt(0), Kind::Plain),
            None => Value::str(txt(0)),
        },
        "text" => Value::str(s!(0)),
        "date#" | "time#" | "timestamp#" => {
            let t = s!(0);
            let own = has(1).then(|| DateFmt::new(&txt(1)));
            let (f, k) = match (&own, name) {
                (Some(f), _) => (f, f.kind()),
                (_, "date#") => (&env.date, Kind::Date),
                (_, "time#") => (&env.time, Kind::Time),
                _ => (&env.ts, Kind::Timestamp),
            };
            let mut r = f.parse(&t, &env.names);
            if r.is_none() && own.is_none() && name != "time#" {
                r = date::parse_iso(&t);
            }
            let fmt = match &own {
                Some(f) => Some(own_fmt(name, f, txt(1))),
                None => env.default_fmt(k),
            };
            r.map_or(Value::str(&t), |x| Value::formatted(x, t.clone(), k, fmt))
        }
        "interval#" => {
            let t = s!(0);
            let f = if has(1) { DateFmt::new(&txt(1)) } else { env.time.clone() };
            let fmt = if has(1) { Fmt::new(Kind::Interval, txt(1)) } else { env.interval_fmt.clone() };
            f.parse_interval(&t).map_or(Value::str(&t), |x| Value::formatted(x, t.clone(), Kind::Interval, Some(fmt)))
        }
        "num#" | "money#" => {
            let t = s!(0);
            let money = name == "money#";
            let f = if has(1) { txt(1) } else if money { env.money_fmt.clone() } else { String::new() };
            let d = if has(2) { txt(2) } else if money { env.mdec.clone() } else { env.dec.clone() };
            let th = if a.len() > 3 { txt(3) } else if money { env.mthou.clone() } else { env.thou.clone() };
            let up = f.to_uppercase();
            let radix = if up.contains("(HEX)") { 16 } else if up.contains("(BIN)") { 2 } else if up.contains("(OCT)") { 8 } else { 10 };
            let parsed = if radix != 10 {
                i64::from_str_radix(t.trim(), radix).ok().map(|x| x as f64)
            } else {
                let i = f.find(['#', '0']).unwrap_or(f.len());
                let j = f.rfind(['#', '0']).map_or(f.len(), |p| p + 1);
                let pct = f.contains('%');
                let (neg, b) = match t.trim().strip_prefix('-') {
                    Some(r) => (true, r),
                    None => (false, t.trim()),
                };
                let b = b.strip_prefix(f[..i].trim()).unwrap_or(b);
                let b = b.strip_suffix(f[j..].trim()).unwrap_or(b).trim();
                let x = parse_number(b, &d, &th).map(|x| if neg { -x } else { x });
                if pct { x.map(|x| tidy(x / 100.0)) } else { x }
            };
            let (k, fmt) = if money {
                (Kind::Money, Some(Rc::new(Fmt { kind: Kind::Money, pattern: f, dec: d, thou: th })))
            } else {
                (Kind::Plain, None)
            };
            parsed.map_or(Value::str(&t), |x| Value::formatted(x, t.clone(), k, fmt))
        }

        // --- Strings
        "len" => Value::num(txt(0).chars().count() as f64),
        "left" => {
            let k = n!(1).max(0.0) as usize;
            st_out(&s!(0).chars().take(k).collect::<String>())
        }
        "right" => {
            let t: Vec<char> = s!(0).chars().collect();
            let k = (n!(1).max(0.0) as usize).min(t.len());
            st_out(&t[t.len() - k..].iter().collect::<String>())
        }
        "mid" => {
            let t = s!(0);
            let (p, k) = (n!(1) as i64, nopt(2).map_or(i64::MAX / 2, |x| x as i64));
            let (b, e) = (p.max(1), p.saturating_add(k).max(1));
            if e <= b {
                return Ok(Value::str(""));
            }
            st_out(&t.chars().skip(b as usize - 1).take((e - b) as usize).collect::<String>())
        }
        "upper" => st_out(&s!(0).to_uppercase()),
        "lower" => st_out(&s!(0).to_lowercase()),
        "capitalize" => {
            let (mut o, mut up) = (String::new(), true);
            for ch in s!(0).chars() {
                if up {
                    o.extend(ch.to_uppercase())
                } else {
                    o.extend(ch.to_lowercase())
                }
                up = !ch.is_alphanumeric() && ch != '\'';
            }
            st_out(&o)
        }
        "trim" => st_out(s!(0).trim_matches(' ')),
        "ltrim" => st_out(s!(0).trim_start_matches(' ')),
        "rtrim" => st_out(s!(0).trim_end_matches(' ')),
        "repeat" => {
            let k = int(1, 1).clamp(0, 1_000_000) as usize;
            Value::str(s!(0).repeat(k))
        }
        "replace" => {
            let (t, f) = (s!(0), s!(1));
            if f.is_empty() {
                return Ok(v(0).clone());
            }
            st_out(&t.replace(&f, &txt(2)))
        }
        "purgechar" | "keepchar" => {
            let (t, set) = (s!(0), txt(1));
            let keep = name == "keepchar";
            st_out(&t.chars().filter(|x| set.contains(*x) == keep).collect::<String>())
        }
        "substringcount" => {
            let (t, p) = (s!(0), s!(1));
            let n = if p.is_empty() { 0 } else { (0..t.len()).filter(|i| t.is_char_boundary(*i) && t[*i..].starts_with(&p)).count() };
            Value::num(n as f64)
        }
        "index" => {
            let (t, p) = (s!(0), s!(1));
            let k = int(2, 1);
            let pos: Vec<usize> = t.char_indices().enumerate().filter(|(_, (b, _))| t[*b..].starts_with(&p)).map(|x| x.0 + 1).collect();
            let i = if k > 0 { k - 1 } else { pos.len() as i64 + k };
            Value::num(if i < 0 { 0.0 } else { pos.get(i as usize).copied().unwrap_or(0) as f64 })
        }
        "findoneof" => {
            let (t, p) = (s!(0), s!(1));
            let k = int(2, 1).max(1) as usize;
            Value::num(t.chars().enumerate().filter(|x| p.contains(x.1)).nth(k - 1).map_or(0.0, |x| x.0 as f64 + 1.0))
        }
        "textbetween" => {
            let (t, d1, d2) = (s!(0), s!(1), s!(2));
            let mut r = t.as_str();
            let mut k = int(3, 1);
            loop {
                let Some(i) = r.find(&d1) else { return Ok(Value::Null) };
                r = &r[i + d1.len()..];
                let Some(j) = r.find(&d2) else { return Ok(Value::Null) };
                k -= 1;
                if k <= 0 {
                    break st_out(&r[..j]);
                }
                r = &r[j + d2.len()..];
            }
        }
        "chr" => char::from_u32(n!(0) as u32).map_or(Value::Null, |x| Value::str(x.to_string())),
        "ord" => s!(0).chars().next().map_or(Value::Null, |x| Value::num(x as u32 as f64)),
        "evaluate" => eval_text(st, &s!(0)).unwrap_or(Value::Null),
        "hash128" => Value::str(hash(&a, 22)),
        "hash160" => Value::str(hash(&a, 27)),
        "hash256" => Value::str(hash(&a, 43)),
        "levenshteindist" => {
            let (x, y): (Vec<char>, Vec<char>) = (s!(0).chars().collect(), s!(1).chars().collect());
            let mut d: Vec<usize> = (0..=y.len()).collect();
            for i in 1..=x.len() {
                let mut p = d[0];
                d[0] = i;
                for j in 1..=y.len() {
                    let t = d[j];
                    d[j] = (t + 1).min(d[j - 1] + 1).min(p + (x[i - 1] != y[j - 1]) as usize);
                    p = t;
                }
            }
            Value::num(d[y.len()] as f64)
        }

        // --- Numbers
        "ceil" | "floor" | "round" => {
            let (x, s, o) = (n!(0), nopt(1).unwrap_or(1.0), nopt(2).unwrap_or(0.0));
            if s == 0.0 {
                return Ok(Value::Null);
            }
            let q = tidy((x - o) / s);
            let q = match name {
                "ceil" => q.ceil(),
                "floor" => q.floor(),
                _ => (q + 0.5).floor(),
            };
            Value::num(tidy(q * s + o))
        }
        "frac" => {
            let x = n!(0);
            Value::num(tidy(x - x.floor()))
        }
        "fabs" => m1(f64::abs),
        "sign" => Value::num(n!(0).partial_cmp(&0.0).map_or(0.0, |o| o as i32 as f64)),
        "div" => {
            let (x, y) = (n!(0).trunc(), n!(1).trunc());
            Value::num((x / y).trunc())
        }
        "mod" => {
            let (x, y) = (n!(0), n!(1));
            if y <= 0.0 || y.fract() != 0.0 || x.fract() != 0.0 {
                return Ok(Value::Null);
            }
            Value::num(x.rem_euclid(y))
        }
        "fmod" => Value::num(tidy(n!(0) % n!(1))),
        "even" | "odd" => {
            let x = n!(0);
            if x.fract() != 0.0 {
                return Ok(Value::Null);
            }
            Value::bool((x.rem_euclid(2.0) == 0.0) == (name == "even"))
        }
        "fact" => {
            let x = n!(0).trunc();
            if !(0.0..=170.0).contains(&x) {
                return Ok(Value::Null);
            }
            Value::num((1..=x as i64).map(|i| i as f64).product())
        }
        "combin" | "permut" => {
            let (p, q) = (n!(0).trunc(), n!(1).trunc());
            if q < 0.0 || q > p || q > 1e6 {
                return Ok(Value::Null);
            }
            let mut r = 1.0;
            for i in 0..q as i64 {
                r *= p - i as f64;
                if name == "combin" {
                    r /= i as f64 + 1.0;
                }
            }
            Value::num(r.round())
        }
        "bitcount" => Value::num((n!(0) as i64 as i32).count_ones() as f64),
        "exp" => m1(f64::exp),
        "log" => m1(f64::ln),
        "log10" => m1(f64::log10),
        "sqr" => m1(|x| x * x),
        "sqrt" => m1(f64::sqrt),
        "pow" => Value::num(n!(0).powf(n!(1))),
        "sin" => m1(f64::sin),
        "cos" => m1(f64::cos),
        "tan" => m1(f64::tan),
        "asin" => m1(f64::asin),
        "acos" => m1(f64::acos),
        "atan" => m1(f64::atan),
        "atan2" => Value::num(n!(0).atan2(n!(1))),
        "sinh" => m1(f64::sinh),
        "cosh" => m1(f64::cosh),
        "tanh" => m1(f64::tanh),
        "pi" => Value::num(std::f64::consts::PI),
        "e" => Value::num(std::f64::consts::E),
        "rand" => Value::num(st.rand()),

        // --- Ranges and finance
        "rangefractile" => {
            need(1)?;
            agg::aggregate("fractile", &[a[1..].to_vec(), vec![a[0].clone()]], false, env)?
        }
        "rangecorrel" => {
            let (x, y): (Vec<_>, Vec<_>) = a.chunks_exact(2).map(|p| (p[0].clone(), p[1].clone())).unzip();
            agg::aggregate("correl", &[x, y], false, env)?
        }
        "rangenpv" => {
            need(1)?;
            agg::aggregate("npv", &[vec![a[0].clone()], a[1..].to_vec()], false, env)?
        }
        _ if name.starts_with("range") => agg::aggregate(&name[5..], &[a.clone()], false, env)?,
        "fv" | "pv" => {
            // (rate, periods, payment [, pv|fv [, type]])
            let (r, k, p, o, t) = (n!(0), n!(1), n!(2), nopt(3).unwrap_or(0.0), nopt(4).unwrap_or(0.0));
            let g = (1.0 + r).powf(k);
            let ann = if r == 0.0 { k } else { (g - 1.0) / r * (1.0 + r * t) };
            Value::num(tidy(if name == "fv" { -(o * g + p * ann) } else { -(o + p * ann) / g }))
        }
        "pmt" => {
            let (r, k, pv, fv, t) = (n!(0), n!(1), n!(2), nopt(3).unwrap_or(0.0), nopt(4).unwrap_or(0.0));
            let g = (1.0 + r).powf(k);
            let ann = if r == 0.0 { k } else { (g - 1.0) / r * (1.0 + r * t) };
            Value::num(tidy(-(pv * g + fv) / ann))
        }
        "nper" => {
            let (r, p, pv, fv, t) = (n!(0), n!(1), n!(2), nopt(3).unwrap_or(0.0), nopt(4).unwrap_or(0.0));
            if r == 0.0 {
                return Ok(Value::num(tidy(-(pv + fv) / p)));
            }
            let q = p * (1.0 + r * t) / r;
            Value::num(tidy(((q - fv) / (pv + q)).ln() / (1.0 + r).ln()))
        }
        "rate" => {
            let (k, p, pv, fv, t) = (n!(0), n!(1), n!(2), nopt(3).unwrap_or(0.0), nopt(4).unwrap_or(0.0));
            let f = |r: f64| {
                let g = (1.0 + r).powf(k);
                let ann = if r == 0.0 { k } else { (g - 1.0) / r * (1.0 + r * t) };
                pv * g + p * ann + fv
            };
            let mut r = 0.01;
            for _ in 0..200 {
                let d = (f(r + 1e-7) - f(r)) / 1e-7;
                let x = r - f(r) / d;
                if !x.is_finite() {
                    return Ok(Value::Null);
                }
                if (x - r).abs() < 1e-13 {
                    break;
                }
                r = x;
            }
            Value::num(r)
        }

        // --- Files
        "filename" | "filebasename" | "filedir" | "fileextension" | "filepath" => {
            let Some((p, _)) = &st.cur_file else { return Ok(Value::Null) };
            let p = p.replace('\\', "/");
            let (dir, f) = p.rsplit_once('/').unwrap_or(("", &p));
            let (b, e) = f.rsplit_once('.').unwrap_or((f, ""));
            Value::str(match name {
                "filename" => f,
                "filebasename" => b,
                "filedir" => dir,
                "fileextension" => e,
                _ => &p,
            })
        }
        "filesize" | "filetime" => {
            let p = match (has(0), &st.cur_file) {
                (true, _) => st.resolver.resolve(&txt(0)),
                (_, Some((_, p))) => Ok(p.clone()),
                _ => return Ok(Value::Null),
            };
            let Ok(md) = p.and_then(|p| std::fs::metadata(p).ctx(E_FILE, "")) else { return Ok(Value::Null) };
            if name == "filesize" {
                Value::num(md.len() as f64)
            } else {
                match md.modified() {
                    Ok(t) => env.fmt_ts(date::from_naive(chrono::DateTime::<chrono::Local>::from(t).naive_local())),
                    Err(_) => Value::Null,
                }
            }
        }
        "qvdcreatetime" | "qvdnooffields" | "qvdnoofrecords" | "qvdfieldname" | "qvdtablename" => {
            let Ok(h) = st.resolver.resolve(&s!(0)).and_then(|p| crate::qvd::read_header(&p)) else {
                return Ok(Value::Null);
            };
            match name {
                "qvdcreatetime" => date::parse_iso(&h.created).map_or(Value::Null, |x| env.fmt_ts(x)),
                "qvdnooffields" => Value::num(h.fields.len() as f64),
                "qvdnoofrecords" => Value::num(h.records as f64),
                "qvdtablename" => Value::str(&h.table),
                _ => usize::try_from(int(1, 0) - 1).ok().and_then(|i| h.fields.get(i)).map_or(Value::Null, |f| Value::str(&f.name)),
            }
        }
        "connectstring" => st.connection.as_ref().map_or(Value::Null, Value::str),
        "getfolderpath" => std::env::var("HOME").map_or(Value::Null, Value::str),

        // --- Tables and system
        "nooftables" => Value::num(st.tables.len() as f64),
        "nooffields" => st.table(&txt(0)).map_or(Value::Null, |t| Value::num(t.fields.len() as f64)),
        "noofrows" => st.table(&txt(0)).map_or(Value::Null, |t| Value::num(t.rows.len() as f64)),
        "tablename" => usize::try_from(int(0, -1)).ok().and_then(|i| st.tables.get(i)).map_or(Value::Null, |t| Value::str(&t.name)),
        "tablenumber" => st.tables.iter().position(|t| t.name == txt(0)).map_or(Value::Null, |i| Value::num(i as f64)),
        "fieldname" => st
            .table(&txt(1))
            .and_then(|t| t.fields.get(usize::try_from(int(0, 0) - 1).ok()?))
            .map_or(Value::Null, Value::str),
        "fieldnumber" => st.table(&txt(1)).map_or(Value::Null, |t| Value::num(t.col(&txt(0)).map_or(0.0, |i| i as f64 + 1.0))),
        "osuser" => std::env::var("USER").or(std::env::var("USERNAME")).map_or(Value::Null, Value::str),
        "computername" => std::env::var("HOSTNAME").map_or(Value::str("localhost"), Value::str),
        "documentname" | "documenttitle" => {
            Value::str(st.script_path.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default())
        }
        "documentpath" => Value::str(st.script_path.to_string_lossy()),
        "engineversion" | "productversion" | "qlikviewversion" => Value::str(concat!("loadcraft ", env!("CARGO_PKG_VERSION"))),
        "rgb" | "argb" => {
            let o = (name == "argb") as usize;
            let al = if o == 1 { n!(0) as i64 } else { 255 };
            let (r, g, b) = (n!(o) as i64, n!(o + 1) as i64, n!(o + 2) as i64);
            Value::num((al << 24 | r << 16 | g << 8 | b) as f64)
        }
        _ => return err(E_SEMANTIC, format!("Unknown or unsupported function: {name}()")),
    })
}

/// Format given to `Date`, `Time#`...: a partial one (`MM/YYYY`) keeps the type of its function, like Qlik.
fn own_fmt(name: &str, f: &DateFmt, pattern: String) -> Rc<Fmt> {
    let kind = match (f.kind(), name.trim_end_matches('#')) {
        (Kind::Plain, "date") => Kind::Date,
        (Kind::Plain, "time") => Kind::Time,
        (Kind::Plain, _) => Kind::Timestamp,
        (k, _) => k,
    };
    Fmt::new(kind, pattern)
}
