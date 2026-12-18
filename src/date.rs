//! Calendar (Qlik serial numbers: day 0 = 1899-12-30), date and time formats.
use crate::value::Kind;

pub const DAY_MS: i64 = 86_400_000;

/// Days elapsed since 1899-12-30.
pub fn serial(y: i64, m: i64, d: i64) -> i64 {
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468 + 25569
}
pub fn civil(s: i64) -> (i64, i64, i64) {
    let z = s - 25569 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}
pub fn days_in_month(y: i64, m: i64) -> i64 {
    month_start(y, m + 1) - month_start(y, m)
}
/// First day of the month; `m` may fall outside 1..12.
pub fn month_start(y: i64, m: i64) -> i64 {
    serial(y + (m - 1).div_euclid(12), (m - 1).rem_euclid(12) + 1, 1)
}
/// 0 = Monday ... 6 = Sunday
pub fn weekday(s: i64) -> i64 {
    (s - 2).rem_euclid(7)
}
/// Splits into whole day and milliseconds of the day.
pub fn split(n: f64) -> (i64, i64) {
    let d = n.floor();
    let ms = ((n - d) * DAY_MS as f64).round() as i64;
    if ms >= DAY_MS {
        (d as i64 + 1, 0)
    } else {
        (d as i64, ms)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Y(usize),
    M(usize),
    D(usize),
    W(usize),
    H(usize),
    Mi(usize),
    S(usize),
    F(usize),
    Tt,
    Lit(char),
    Open,
    Close,
}

#[derive(Debug, Clone)]
pub struct DateFmt {
    pub toks: Vec<Tok>,
    pub has_tt: bool,
}

#[derive(Debug, Clone)]
pub struct Names {
    pub months: Vec<String>,
    pub long_months: Vec<String>,
    pub days: Vec<String>,
    pub long_days: Vec<String>,
}

impl DateFmt {
    pub fn new(f: &str) -> DateFmt {
        let c: Vec<char> = f.chars().collect();
        // “dd.mm.yyyy” without a time: lowercase m means the month.
        let m_is_month = !f.contains('M') && !f.contains(['h', 'H']) && f.contains(['y', 'Y', 'd', 'D']);
        let mut toks = vec![];
        let mut i = 0;
        while i < c.len() {
            let ch = c[i];
            let mut n = 1;
            while i + n < c.len() && c[i + n] == ch {
                n += 1;
            }
            let t = match ch {
                'Y' | 'y' => Tok::Y(n),
                'M' => Tok::M(n),
                'm' if m_is_month => Tok::M(n),
                'm' => Tok::Mi(n),
                'D' | 'd' => Tok::D(n),
                'W' | 'w' => Tok::W(n),
                'h' | 'H' => Tok::H(n),
                's' | 'S' => Tok::S(n),
                'f' | 'F' => Tok::F(n),
                'T' | 't' if n >= 2 => {
                    i += 2;
                    toks.push(Tok::Tt);
                    continue;
                }
                '[' => Tok::Open,
                ']' => Tok::Close,
                _ => Tok::Lit(ch),
            };
            if matches!(t, Tok::Lit(_) | Tok::Open | Tok::Close) {
                toks.push(t);
                i += 1;
            } else {
                toks.push(t);
                i += n;
            }
        }
        let has_tt = toks.contains(&Tok::Tt);
        DateFmt { toks, has_tt }
    }

    /// Kind of value displayed with this format.
    pub fn kind(&self) -> Kind {
        let h = |f: fn(&Tok) -> bool| self.toks.iter().any(f);
        let ymd = h(|t| matches!(t, Tok::Y(_))) && h(|t| matches!(t, Tok::M(_))) && h(|t| matches!(t, Tok::D(_)));
        let any_date = h(|t| matches!(t, Tok::Y(_) | Tok::M(_) | Tok::D(_) | Tok::W(_)));
        let time = h(|t| matches!(t, Tok::H(_)));
        match (ymd, any_date, time) {
            (true, _, true) => Kind::Timestamp,
            (true, _, false) => Kind::Date,
            (false, false, true) => Kind::Time,
            _ => Kind::Plain,
        }
    }

    pub fn format(&self, n: f64, names: &Names) -> String {
        let (day, ms) = split(n);
        let (y, m, d) = civil(day);
        self.render(y, m, d, weekday(day), ms / 3_600_000, ms, names)
    }

    /// Interval: hours accumulate if the format has no days.
    pub fn format_interval(&self, n: f64, names: &Names) -> String {
        let total = (n.abs() * DAY_MS as f64).round() as i64;
        let (days, ms) = (total / DAY_MS, total % DAY_MS);
        let has_d = self.toks.iter().any(|t| matches!(t, Tok::D(_)));
        let has_h = self.toks.iter().any(|t| matches!(t, Tok::H(_)));
        let hours = ms / 3_600_000 + if has_d { 0 } else { days * 24 };
        let mut out = String::new();
        for t in &self.toks {
            match t {
                Tok::H(w) => out += &format!("{:0w$}", hours, w = *w),
                Tok::D(w) => out += &format!("{:0w$}", days, w = *w),
                Tok::Mi(w) if !has_h => out += &format!("{:0w$}", total / 60_000, w = *w),
                Tok::Tt => {}
                _ => out += &DateFmt { toks: vec![t.clone()], has_tt: false }.render(0, 1, days, 0, hours, ms, names),
            }
        }
        if n < 0.0 {
            format!("-{out}")
        } else {
            out
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render(&self, y: i64, m: i64, d: i64, wd: i64, hour: i64, ms: i64, names: &Names) -> String {
        let mut o = String::new();
        // [.fff]: optional fraction, omitted when zero
        let mut skip = false;
        let pick = |v: &Vec<String>, i: i64| v.get(i as usize).cloned().unwrap_or_default();
        for t in &self.toks {
            match t {
                Tok::Open => skip = ms % 1000 == 0,
                Tok::Close => skip = false,
                _ if skip => {}
                Tok::Y(1..=2) => o += &format!("{:02}", y.rem_euclid(100)),
                Tok::Y(_) => o += &format!("{:04}", y),
                Tok::M(w @ 1..=2) => o += &format!("{:0w$}", m, w = *w),
                Tok::M(3) => o += &pick(&names.months, m - 1),
                Tok::M(_) => o += &pick(&names.long_months, m - 1),
                Tok::D(w) => o += &format!("{:0w$}", d, w = (*w).min(2)),
                Tok::W(1..=2) => o += &format!("{}", wd),
                Tok::W(3) => o += &pick(&names.days, wd),
                Tok::W(_) => o += &pick(&names.long_days, wd),
                Tok::H(w) => {
                    let h = if self.has_tt { (hour + 11) % 12 + 1 } else { hour };
                    o += &format!("{:0w$}", h, w = *w)
                }
                Tok::Mi(w) => o += &format!("{:0w$}", ms / 60_000 % 60, w = *w),
                Tok::S(w) => o += &format!("{:0w$}", ms / 1000 % 60, w = *w),
                Tok::F(w) => {
                    let f = format!("{:03}", ms % 1000);
                    o += &format!("{:0<w$}", &f[..(*w).min(3)], w = *w)
                }
                Tok::Tt => o += if hour < 12 { "AM" } else { "PM" },
                Tok::Lit(c) => o.push(*c),
            }
        }
        o
    }

    /// Parsing that is strict on separators, lenient on the number of digits;
    /// the end of the time part (missing minutes excluded) is optional.
    pub fn parse(&self, s: &str, names: &Names) -> Option<f64> {
        let c: Vec<char> = s.trim().chars().collect();
        let mut i = 0;
        let (mut y, mut m, mut d): (Option<i64>, Option<i64>, Option<i64>) = (None, None, None);
        let (mut h, mut mi, mut sec, mut frac) = (None, None, None, 0f64);
        let mut pm = None;
        let mut k = 0;
        while k < self.toks.len() {
            if i >= c.len() {
                // The rest may be missing if it only consists of optional time items.
                let rest = &self.toks[k..];
                let ok = rest.iter().all(|t| !matches!(t, Tok::Y(_) | Tok::M(_) | Tok::D(_)))
                    && (mi.is_some() || h.is_none() && (y.is_some() || d.is_some()));
                if ok || rest.iter().all(|t| matches!(t, Tok::Open | Tok::Close)) {
                    break;
                }
                return None;
            }
            let packed = matches!(
                self.toks.get(k + 1),
                Some(Tok::Y(_) | Tok::M(1..=2) | Tok::D(_) | Tok::H(_) | Tok::Mi(_) | Tok::S(_) | Tok::F(_))
            );
            let mut digits = |w: usize, max: usize| -> Option<i64> {
                let lim = if packed { w } else { max };
                let st = i;
                while i < c.len() && i - st < lim && c[i].is_ascii_digit() {
                    i += 1;
                }
                if i == st || (packed && i - st != w) {
                    return None;
                }
                c[st..i].iter().collect::<String>().parse().ok()
            };
            match &self.toks[k] {
                Tok::Y(w) => {
                    let v = digits(*w, 4)?;
                    let v2 = if v < 100 { if v >= 50 { 1900 + v } else { 2000 + v } } else { v };
                    y = Some(v2)
                }
                Tok::M(w @ 1..=2) => m = Some(digits(*w, 2)?),
                Tok::M(w) => {
                    let list = if *w == 3 { &names.months } else { &names.long_months };
                    let rest: String = c[i..].iter().collect::<String>().to_lowercase();
                    let mut best: Option<(usize, usize)> = None;
                    for l in [list, &names.months, &names.long_months] {
                        for (ix, nm) in l.iter().enumerate() {
                            let nl = nm.to_lowercase();
                            if !nl.is_empty() && rest.starts_with(&nl) && best.map_or(true, |b| nl.chars().count() > b.1) {
                                best = Some((ix, nl.chars().count()));
                            }
                        }
                    }
                    let (ix, l) = best?;
                    m = Some(ix as i64 + 1);
                    i += l;
                }
                Tok::D(w) => d = Some(digits(*w, 2)?),
                Tok::W(_) => {
                    while i < c.len() && (c[i].is_alphanumeric() || c[i] == '.') {
                        i += 1
                    }
                }
                Tok::H(w) => h = Some(digits(*w, 2)?),
                Tok::Mi(w) => mi = Some(digits(*w, 2)?),
                Tok::S(w) => sec = Some(digits(*w, 2)?),
                Tok::F(_) => {
                    let st = i;
                    while i < c.len() && c[i].is_ascii_digit() {
                        i += 1
                    }
                    if i > st {
                        frac = format!("0.{}", c[st..i].iter().collect::<String>()).parse().ok()?;
                    }
                }
                Tok::Tt => {
                    let r: String = c[i..].iter().take(2).collect::<String>().to_lowercase();
                    if r == "am" || r == "pm" {
                        pm = Some(r == "pm");
                        i += 2;
                    }
                }
                Tok::Lit(l) => {
                    if c[i] == *l {
                        i += 1;
                    } else if *l == ' ' && matches!(self.toks.get(k + 1), Some(Tok::Tt)) {
                    } else {
                        return None;
                    }
                }
                Tok::Open => {
                    // Optional group: skipped if its first literal does not match.
                    if let Some(Tok::Lit(l)) = self.toks.get(k + 1) {
                        if c[i] != *l {
                            while k < self.toks.len() && self.toks[k] != Tok::Close {
                                k += 1;
                            }
                        }
                    }
                }
                Tok::Close => {}
            }
            k += 1;
        }
        if i < c.len() {
            return None;
        }
        let mut out = 0f64;
        if y.is_some() || m.is_some() || d.is_some() {
            let (yy, mm, dd) = (y.unwrap_or_else(this_year), m.unwrap_or(1), d.unwrap_or(1));
            if !(1..=12).contains(&mm) || dd < 1 || dd > days_in_month(yy, mm) {
                return None;
            }
            out = serial(yy, mm, dd) as f64;
        }
        if let Some(mut hh) = h {
            if let Some(p) = pm {
                if !(1..=12).contains(&hh) {
                    return None;
                }
                hh = hh % 12 + if p { 12 } else { 0 };
            }
            let (mi, s) = (mi.unwrap_or(0), sec.unwrap_or(0));
            if hh > 24 || mi > 59 || s > 59 {
                return None;
            }
            out += (hh * 3600 + mi * 60 + s) as f64 / 86400.0 + frac / 86400.0;
        }
        Some(out)
    }

    /// Parses an interval: unbounded numbers of days/hours/minutes.
    pub fn parse_interval(&self, s: &str) -> Option<f64> {
        let s = s.trim();
        let (neg, s) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s),
        };
        let c: Vec<char> = s.chars().collect();
        let (mut i, mut tot, mut seen) = (0, 0f64, false);
        for t in &self.toks {
            if i >= c.len() {
                break;
            }
            let unit = match t {
                Tok::D(_) => 1.0,
                Tok::H(_) => 24.0,
                Tok::Mi(_) => 1440.0,
                Tok::S(_) => 86400.0,
                Tok::F(_) => 0.0,
                Tok::Lit(l) => {
                    if c[i] != *l {
                        return None;
                    }
                    i += 1;
                    continue;
                }
                _ => continue,
            };
            let st = i;
            while i < c.len() && c[i].is_ascii_digit() {
                i += 1;
            }
            if st == i {
                return None;
            }
            let v: String = c[st..i].iter().collect();
            tot += if unit == 0.0 { format!("0.{v}").parse::<f64>().ok()? / 86400.0 } else { v.parse::<f64>().ok()? / unit };
            seen = true;
        }
        (seen && i >= c.len()).then_some(if neg { -tot } else { tot })
    }
}

/// ISO 8601, with an optional time offset converted to UTC.
pub fn parse_iso(s: &str) -> Option<f64> {
    let s = s.trim();
    let b = s.as_bytes();
    if b.len() < 10 || !s.is_ascii() || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d): (i64, i64, i64) = (s[..4].parse().ok()?, s[5..7].parse().ok()?, s[8..10].parse().ok()?);
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let base = serial(y, m, d) as f64;
    if b.len() == 10 {
        return Some(base);
    }
    if b[10] != b'T' && b[10] != b' ' {
        return None;
    }
    let mut t = &s[11..];
    let mut off = 0f64;
    if let Some(r) = t.strip_suffix('Z') {
        t = r;
    } else if let Some(p) = t.rfind(['+', '-']) {
        let o = t[p + 1..].replace(':', "");
        if o.len() != 4 && o.len() != 2 {
            return None;
        }
        let hh: f64 = o[..2].parse().ok()?;
        let mm: f64 = if o.len() == 4 { o[2..].parse().ok()? } else { 0.0 };
        off = (hh * 60.0 + mm) / 1440.0 * if t.as_bytes()[p] == b'-' { -1.0 } else { 1.0 };
        t = &t[..p];
    }
    let p: Vec<&str> = t.split(':').collect();
    if p.len() < 2 || p.len() > 3 {
        return None;
    }
    let h: f64 = p[0].parse().ok()?;
    let mi: f64 = p[1].parse().ok()?;
    let se: f64 = if p.len() == 3 { p[2].parse().ok()? } else { 0.0 };
    if h > 24.0 || mi >= 60.0 || se >= 61.0 {
        return None;
    }
    Some(base + (h * 3600.0 + mi * 60.0 + se) / 86400.0 - off)
}

pub fn this_year() -> i64 {
    use chrono::Datelike;
    chrono::Local::now().year() as i64
}
pub fn now_local() -> f64 {
    from_naive(chrono::Local::now().naive_local())
}
pub fn from_naive(t: chrono::NaiveDateTime) -> f64 {
    25569.0 + t.and_utc().timestamp() as f64 / 86400.0
}
/// ISO form for SQL.
pub fn iso_date(n: f64) -> String {
    let (y, m, d) = civil(n.floor() as i64);
    format!("{y:04}-{m:02}-{d:02}")
}
pub fn iso_time(ms: i64, millis: bool) -> String {
    let s = format!("{:02}:{:02}:{:02}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    if millis {
        format!("{s}.{:03}", ms % 1000)
    } else {
        s
    }
}
