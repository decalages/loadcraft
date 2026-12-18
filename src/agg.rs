//! Aggregation functions, shared with the Range* functions.
use crate::env::NumEnv;
use crate::value::*;
use std::collections::{HashMap, HashSet};

const AGGS: &[&str] = &[
    "sum", "avg", "min", "max", "count", "only", "mode", "firstvalue", "lastvalue", "firstsortedvalue", "concat",
    "minstring", "maxstring", "numericcount", "textcount", "nullcount", "missingcount", "stdev", "sterr", "skew",
    "kurtosis", "correl", "fractile", "fractileexc", "median", "linest_m", "linest_b", "linest_r2", "npv", "irr",
    "xnpv", "xirr",
];
pub fn is_agg(n: &str) -> bool {
    AGGS.contains(&n)
}

/// Rate at which `f` is zero; scan, then bisection.
fn solve(f: impl Fn(f64) -> f64) -> Value {
    let mut grid: Vec<f64> = (-99..100).map(|i| i as f64 / 100.0).collect();
    grid.extend((1..200).map(|i| 1.0 + i as f64 * 0.25));
    let mut best: Option<(f64, f64)> = None;
    for w in grid.windows(2) {
        let (a, b) = (f(w[0]), f(w[1]));
        if a == 0.0 {
            return Value::num(w[0]);
        }
        if a.is_finite() && b.is_finite() && a * b < 0.0 && best.map_or(true, |x| w[0].abs() < x.0.abs()) {
            best = Some((w[0], w[1]));
        }
    }
    let Some((mut lo, mut hi)) = best else { return Value::Null };
    for _ in 0..200 {
        let m = (lo + hi) / 2.0;
        if f(lo) * f(m) <= 0.0 {
            hi = m
        } else {
            lo = m
        }
    }
    Value::num(tidy((lo + hi) / 2.0))
}

/// `cols[k][i]`: argument k evaluated on row i of the group.
pub fn aggregate(name: &str, cols: &[Vec<Value>], distinct: bool, env: &NumEnv) -> R<Value> {
    let empty = vec![];
    let mut v = cols.first().unwrap_or(&empty).clone();
    if distinct && !matches!(name, "concat" | "firstsortedvalue") {
        let mut seen = HashSet::new();
        v.retain(|x| seen.insert(x.key()));
    }
    let arg = |k: usize| cols.get(k).and_then(|c| c.first()).cloned();
    let nums = || -> Vec<f64> { v.iter().filter_map(|x| env.num(x)).collect() };
    let opt = |o: Option<f64>| o.map_or(Value::Null, |n| Value::num(tidy(n)));
    let pairs = || -> Vec<(f64, f64)> {
        let b = cols.get(1).unwrap_or(&empty);
        cols[0].iter().zip(b).filter_map(|(x, y)| Some((env.num(x)?, env.num(y)?))).collect()
    };
    let moments = |x: &[f64]| {
        let n = x.len() as f64;
        let m = x.iter().sum::<f64>() / n;
        let sd = (x.iter().map(|a| (a - m).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
        (n, m, sd)
    };
    Ok(match name {
        "sum" => Value::num(tidy(nums().iter().sum::<f64>())),
        "avg" => {
            let x = nums();
            opt((!x.is_empty()).then(|| x.iter().sum::<f64>() / x.len() as f64))
        }
        "min" | "max" => {
            let mut x = nums();
            x.sort_by(|a, b| a.total_cmp(b));
            x.dedup();
            if name == "max" {
                x.reverse();
            }
            let rank = arg(1).and_then(|r| env.num(&r)).unwrap_or(1.0);
            if rank < 1.0 {
                Value::Null
            } else {
                x.get(rank as usize - 1).map_or(Value::Null, |n| Value::num(*n))
            }
        }
        "count" => Value::num(v.iter().filter(|x| !x.is_null()).count() as f64),
        "numericcount" => Value::num(v.iter().filter(|x| env.num(x).is_some()).count() as f64),
        "textcount" => Value::num(v.iter().filter(|x| !x.is_null() && env.num(x).is_none()).count() as f64),
        "nullcount" => Value::num(cols[0].iter().filter(|x| x.is_null()).count() as f64),
        "missingcount" => Value::num(v.iter().filter(|x| env.num(x).is_none()).count() as f64),
        "only" => {
            let mut it = v.iter().filter(|x| !x.is_null());
            match it.next() {
                Some(f) if it.all(|x| x.key() == f.key()) => f.clone(),
                _ => Value::Null,
            }
        }
        "mode" => {
            let mut n: HashMap<Key, (usize, &Value)> = HashMap::new();
            for x in v.iter().filter(|x| !x.is_null()) {
                n.entry(x.key()).or_insert((0, x)).0 += 1;
            }
            let m = n.values().map(|x| x.0).max().unwrap_or(0);
            let top: Vec<_> = n.values().filter(|x| x.0 == m).collect();
            if top.len() == 1 {
                top[0].1.clone()
            } else {
                Value::Null
            }
        }
        "firstvalue" => v.first().cloned().unwrap_or(Value::Null),
        "lastvalue" => v.last().cloned().unwrap_or(Value::Null),
        "firstsortedvalue" => {
            let w = cols.get(1).unwrap_or(&empty);
            let rank = arg(2).and_then(|r| env.num(&r)).unwrap_or(1.0).max(1.0) as usize;
            let mut p: Vec<(f64, &Value)> = v.iter().zip(w).filter_map(|(x, y)| Some((env.num(y)?, x))).collect();
            p.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut ranks: Vec<f64> = p.iter().map(|x| x.0).collect();
            ranks.dedup();
            let Some(k) = ranks.get(rank - 1) else { return Ok(Value::Null) };
            let mut it = p.iter().filter(|x| x.0 == *k).map(|x| x.1);
            let first = it.next().unwrap();
            if distinct || it.all(|x| x.key() == first.key()) {
                first.clone()
            } else {
                Value::Null
            }
        }
        "concat" => {
            let delim = arg(1).map(|d| d.text()).unwrap_or_default();
            let mut p: Vec<(f64, String, Key)> = v
                .iter()
                .enumerate()
                .filter(|x| !x.1.is_null())
                .map(|(i, x)| {
                    let w = cols.get(2).and_then(|c| c.get(i)).and_then(|y| env.num(y)).unwrap_or(0.0);
                    (w, x.text(), x.key())
                })
                .collect();
            p.sort_by(|a, b| {
                a.0.total_cmp(&b.0).then_with(|| match (&a.2, &b.2) {
                    (Key::Num(x), Key::Num(y)) => f64::from_bits(*x).total_cmp(&f64::from_bits(*y)),
                    _ => a.1.cmp(&b.1),
                })
            });
            if distinct {
                let mut s = HashSet::new();
                p.retain(|x| s.insert(x.2.clone()));
            }
            Value::str(p.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(&delim))
        }
        "minstring" | "maxstring" => {
            let it = v.iter().filter(|x| !x.is_null()).map(|x| x.text());
            (if name == "minstring" { it.min() } else { it.max() }).map_or(Value::Null, |s| env.interpret(&s))
        }
        "stdev" | "sterr" => {
            let x = nums();
            if x.len() < 2 {
                return Ok(Value::Null);
            }
            let (n, _, sd) = moments(&x);
            Value::num(tidy(if name == "stdev" { sd } else { sd / n.sqrt() }))
        }
        "skew" => {
            let x = nums();
            if x.len() < 3 {
                return Ok(Value::Null);
            }
            let (n, m, sd) = moments(&x);
            Value::num(tidy(n / ((n - 1.0) * (n - 2.0)) * x.iter().map(|a| ((a - m) / sd).powi(3)).sum::<f64>()))
        }
        "kurtosis" => {
            let x = nums();
            if x.len() < 4 {
                return Ok(Value::Null);
            }
            let (n, m, sd) = moments(&x);
            let s = x.iter().map(|a| ((a - m) / sd).powi(4)).sum::<f64>();
            Value::num(tidy(
                n * (n + 1.0) / ((n - 1.0) * (n - 2.0) * (n - 3.0)) * s
                    - 3.0 * (n - 1.0).powi(2) / ((n - 2.0) * (n - 3.0)),
            ))
        }
        "median" | "fractile" | "fractileexc" => {
            let mut x = nums();
            x.sort_by(|a, b| a.total_cmp(b));
            let f = if name == "median" { 0.5 } else { arg(1).and_then(|r| env.num(&r)).unwrap_or(0.5) };
            if x.is_empty() || !(0.0..=1.0).contains(&f) {
                return Ok(Value::Null);
            }
            let n = x.len() as f64;
            let p = if name == "fractileexc" { f * (n + 1.0) - 1.0 } else { f * (n - 1.0) };
            if p < 0.0 || p > n - 1.0 {
                return Ok(Value::Null);
            }
            let i = p.floor() as usize;
            let hi = x[(i + 1).min(x.len() - 1)];
            Value::num(tidy(x[i] + (hi - x[i]) * p.fract()))
        }
        "correl" | "linest_m" | "linest_b" | "linest_r2" => {
            // linest_*(y, x)
            let p = pairs();
            let n = p.len() as f64;
            if p.len() < 2 {
                return Ok(Value::Null);
            }
            let (my, mx) = (p.iter().map(|a| a.0).sum::<f64>() / n, p.iter().map(|a| a.1).sum::<f64>() / n);
            let sxy: f64 = p.iter().map(|a| (a.0 - my) * (a.1 - mx)).sum();
            let sxx: f64 = p.iter().map(|a| (a.1 - mx).powi(2)).sum();
            let syy: f64 = p.iter().map(|a| (a.0 - my).powi(2)).sum();
            let r = sxy / (sxx * syy).sqrt();
            Value::num(tidy(match name {
                "correl" => r,
                "linest_m" => sxy / sxx,
                "linest_b" => my - sxy / sxx * mx,
                _ => r * r,
            }))
        }
        "npv" => {
            // NPV(rate, value)
            let r = arg(0).and_then(|r| env.num(&r));
            let x: Vec<f64> = cols.get(1).unwrap_or(&empty).iter().filter_map(|a| env.num(a)).collect();
            opt(r.map(|r| x.iter().enumerate().map(|(i, a)| a / (1.0 + r).powi(i as i32 + 1)).sum()))
        }
        "irr" => {
            let x = nums();
            solve(|r| x.iter().enumerate().map(|(i, a)| a / (1.0 + r).powi(i as i32)).sum())
        }
        "xirr" => {
            let p = pairs();
            let Some(d0) = p.first().map(|x| x.1) else { return Ok(Value::Null) };
            solve(|r| p.iter().map(|(a, d)| a / (1.0 + r).powf((d - d0) / 365.0)).sum())
        }
        "xnpv" => {
            let r = arg(0).and_then(|r| env.num(&r));
            let (x, d) = (cols.get(1).unwrap_or(&empty), cols.get(2).unwrap_or(&empty));
            let p: Vec<(f64, f64)> = x.iter().zip(d).filter_map(|(a, b)| Some((env.num(a)?, env.num(b)?))).collect();
            match (r, p.first()) {
                (Some(r), Some(f)) => {
                    Value::num(tidy(p.iter().map(|(a, d)| a / (1.0 + r).powf((d - f.1) / 365.0)).sum()))
                }
                _ => Value::Null,
            }
        }
        _ => return err(E_SEMANTIC, format!("Unsupported aggregation: {name}()")),
    })
}
