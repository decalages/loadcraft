//! Read-only SQL connections (the script's SELECT statements).
use crate::env::NumEnv;
use crate::files::Data_;
use crate::value::*;
use mysql::prelude::Queryable;

pub enum Conn {
    Sqlite(rusqlite::Connection),
    Mysql(Box<mysql::Conn>),
}

pub fn mysql_open(url: &str) -> R<mysql::Conn> {
    let o = mysql::Opts::from_url(url).map_err(|_| QErr { code: E_NODB, msg: "Invalid MySQL URL (expected: mysql://user:password@host:3306/database)".into() })?;
    mysql::Conn::new(o).map_err(|e| match e {
        mysql::Error::MySqlError(e) => format!("{} (error {})", e.message, e.code),
        e => e.to_string(),
    }).ctx(E_NODB, "MySQL connection")
}

impl Conn {
    pub fn open(url: &str) -> R<Conn> {
        if url.starts_with("mysql://") {
            return Ok(Conn::Mysql(Box::new(mysql_open(url)?)));
        }
        let p = url.strip_prefix("sqlite://").or(url.strip_prefix("sqlite:")).unwrap_or(url);
        let c = rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ctx(E_NODB, format!("Opening SQLite database {p}"))?;
        Ok(Conn::Sqlite(c))
    }

    pub fn query(&mut self, sql: &str, env: &NumEnv) -> R<Data_> {
        let w = sql.trim_start().split(|c: char| !c.is_alphabetic()).next().unwrap_or("").to_lowercase();
        if !["select", "with", "show", "describe", "values", ""].contains(&w.as_str()) {
            return err(E_DB, format!("Only read queries are executed; refused: {w}"));
        }
        let when = |n: f64| if n.fract() == 0.0 { env.fmt_date(n) } else { env.fmt_ts(n) };
        match self {
            Conn::Sqlite(c) => {
                let mut q = c.prepare(sql).ctx(E_DB, "SQL")?;
                let fields: Vec<String> = q.column_names().iter().map(|s| s.to_string()).collect();
                let decl: Vec<bool> = q
                    .columns()
                    .iter()
                    .map(|c| c.decl_type().is_some_and(|t| t.to_uppercase().starts_with("DATE") || t.to_uppercase().starts_with("TIMESTAMP")))
                    .collect();
                let mut rows = vec![];
                let mut it = q.query([]).ctx(E_DB, "SQL")?;
                while let Some(r) = it.next().ctx(E_DB, "SQL")? {
                    let mut v = Vec::with_capacity(fields.len());
                    for (i, is_date) in decl.iter().enumerate() {
                        use rusqlite::types::ValueRef::*;
                        v.push(match r.get_ref(i).ctx(E_DB, "SQL")? {
                            Null => Value::Null,
                            Integer(n) => int(n),
                            Real(n) => Value::num(n),
                            Text(t) | Blob(t) => {
                                let s = String::from_utf8_lossy(t);
                                match crate::date::parse_iso(&s).filter(|_| *is_date) {
                                    Some(n) => when(n),
                                    None => Value::str(s),
                                }
                            }
                        });
                    }
                    rows.push(v);
                }
                Ok(Data_ { fields, rows })
            }
            Conn::Mysql(c) => {
                use mysql::consts::ColumnType as C;
                // Prepared statement: the binary protocol preserves types.
                let st = c.prep(sql).ctx(E_DB, "SQL")?;
                let res = c.exec_iter(st, ()).ctx(E_DB, "SQL")?;
                let cols: Vec<(String, C)> = res.columns().as_ref().iter().map(|c| (c.name_str().into_owned(), c.column_type())).collect();
                let mut rows = vec![];
                for r in res {
                    let r = r.ctx(E_DB, "SQL")?;
                    let mut v = Vec::with_capacity(cols.len());
                    for (x, (_, t)) in r.unwrap().into_iter().zip(&cols) {
                        use mysql::Value as M;
                        v.push(match x {
                            M::NULL => Value::Null,
                            M::Int(n) => int(n),
                            M::UInt(n) => i64::try_from(n).map_or_else(|_| Value::str(n.to_string()), int),
                            M::Float(n) => Value::num(n.to_string().parse().unwrap_or(n as f64)),
                            M::Double(n) => Value::num(n),
                            M::Date(y, m, d, h, mi, s, us) => {
                                if m == 0 || d == 0 {
                                    Value::Null
                                } else {
                                    let day = crate::date::serial(y as i64, m as i64, d as i64) as f64;
                                    let t = (h as f64 * 3600.0 + mi as f64 * 60.0 + s as f64 + us as f64 / 1e6) / 86400.0;
                                    if t == 0.0 { env.fmt_date(day) } else { env.fmt_ts(day + t) }
                                }
                            }
                            M::Time(neg, d, h, mi, s, _) => {
                                let t = d as f64 + (h as f64 * 3600.0 + mi as f64 * 60.0 + s as f64) / 86400.0;
                                let t = if neg { -t } else { t };
                                Value::dual(t, env.time.format_interval(t, &env.names), if (0.0..1.0).contains(&t) { Kind::Time } else { Kind::Interval })
                            }
                            M::Bytes(b) => {
                                let s = String::from_utf8_lossy(&b).into_owned();
                                match t {
                                    C::MYSQL_TYPE_DECIMAL | C::MYSQL_TYPE_NEWDECIMAL => s.parse().map_or(Value::str(&s), Value::num),
                                    _ => Value::str(s),
                                }
                            }
                        });
                    }
                    rows.push(v);
                }
                Ok(Data_ { fields: cols.into_iter().map(|c| c.0).collect(), rows })
            }
        }
    }
}

/// Beyond 2^53 an integer does not fit in a Qlik number: kept as text.
fn int(n: i64) -> Value {
    if n.unsigned_abs() <= 1 << 53 { Value::num(n as f64) } else { Value::str(n.to_string()) }
}
