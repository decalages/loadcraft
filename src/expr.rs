//! Lexer and expressions.
use crate::value::*;

#[derive(Debug, Clone, PartialEq)]
pub enum T {
    Num(f64),
    Str(String),
    /// Identifier; `quoted` for [x], "x" or `x`.
    Id(String, bool),
    Op(&'static str),
    Other(char),
    End,
}
#[derive(Debug, Clone)]
pub struct Token {
    pub t: T,
    pub start: usize,
    pub end: usize,
}

const OPS: &[&str] =
    &["<=", ">=", "<>", "<<", ">>", "(", ")", ",", "+", "-", "*", "/", "=", "<", ">", "&", ":", ";", "{", "}"];

pub fn lex(s: &str) -> Vec<Token> {
    let mut out = vec![];
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        let c = s[i..].chars().next().unwrap();
        let start = i;
        if c.is_whitespace() || c == '\u{feff}' {
            i += c.len_utf8();
            continue;
        }
        let close = match c {
            '\'' => Some('\''),
            '"' => Some('"'),
            '`' => Some('`'),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(q) = close {
            let mut txt = String::new();
            i += 1;
            while i < s.len() {
                let d = s[i..].chars().next().unwrap();
                i += d.len_utf8();
                if d == q {
                    if s[i..].starts_with(q) {
                        i += 1;
                        txt.push(q);
                        continue;
                    }
                    break;
                }
                txt.push(d);
            }
            let t = if c == '\'' { T::Str(txt) } else { T::Id(txt, true) };
            out.push(Token { t, start, end: i });
            continue;
        }
        if c.is_ascii_digit() || (c == '.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let mut j = i;
            let (mut dot, mut exp) = (false, false);
            while j < b.len() {
                match b[j] {
                    b'0'..=b'9' => {}
                    b'.' if !dot && !exp => dot = true,
                    b'e' | b'E' if !exp => {
                        let k = if matches!(b.get(j + 1), Some(b'+' | b'-')) { j + 2 } else { j + 1 };
                        if !b.get(k).is_some_and(|d| d.is_ascii_digit()) {
                            break;
                        }
                        exp = true;
                        j = k;
                    }
                    _ => break,
                }
                j += 1;
            }
            // “2020Sales”: name starting with digits
            if !s[j..].starts_with(|c: char| c.is_alphabetic() || c == '_') {
                out.push(Token { t: T::Num(s[i..j].parse().unwrap_or(0.0)), start, end: j });
                i = j;
                continue;
            }
        }
        let idc = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '#' | '%' | '$' | '@' | '\\' | '~' | '?' | '!');
        if idc(c) {
            let mut j = i;
            while let Some(d) = s[j..].chars().next().filter(|d| idc(*d)) {
                j += d.len_utf8();
            }
            // Fixed position @1:5, @57:n, @1:4U
            if c == '@' && s[i + 1..j].bytes().all(|d| d.is_ascii_digit()) && j > i + 1 && s[j..].starts_with(':') {
                let k = s[j + 1..].find(|d: char| !d.is_ascii_alphanumeric()).map_or(s.len(), |p| p + j + 1);
                if k > j + 1 {
                    j = k;
                }
            }
            out.push(Token { t: T::Id(s[i..j].to_string(), false), start, end: j });
            i = j;
            continue;
        }
        if let Some(op) = OPS.iter().find(|o| s[i..].starts_with(**o)) {
            i += op.len();
            out.push(Token { t: T::Op(op), start, end: i });
        } else {
            i += c.len_utf8();
            out.push(Token { t: T::Other(c), start, end: i });
        }
    }
    out.push(Token { t: T::End, start: s.len(), end: s.len() });
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Or,
    Xor,
    And,
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Like,
    Precedes,
    Follows,
    Cat,
    Add,
    Sub,
    Mul,
    Div,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    Neg,
    Pos,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Lit(Value),
    Field(String, bool),
    /// Resolved field: input column index
    Col(usize),
    Un(Op, Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    /// `id` identifies the call (row-generating SubField)
    Call { name: String, args: Vec<Expr>, distinct: bool, id: usize },
}

pub struct Parser<'a> {
    pub src: &'a str,
    pub toks: Vec<Token>,
    pub i: usize,
    next_id: usize,
}

impl<'a> Parser<'a> {
    pub fn new(src: &'a str) -> Self {
        Parser { src, toks: lex(src), i: 0, next_id: 0 }
    }
    pub fn peek(&self) -> &T {
        &self.toks[self.i].t
    }
    pub fn peek_at(&self, n: usize) -> &T {
        &self.toks[(self.i + n).min(self.toks.len() - 1)].t
    }
    pub fn pos(&self) -> usize {
        self.toks[self.i].start
    }
    pub fn next(&mut self) -> T {
        let t = self.toks[self.i].t.clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }
    pub fn at_end(&self) -> bool {
        matches!(self.peek(), T::End | T::Op(";"))
    }
    pub fn is_kw_at(&self, n: usize, k: &str) -> bool {
        matches!(self.peek_at(n), T::Id(s, false) if s.eq_ignore_ascii_case(k))
    }
    pub fn is_kw(&self, k: &str) -> bool {
        self.is_kw_at(0, k)
    }
    pub fn kw(&mut self, k: &str) -> bool {
        let r = self.is_kw(k);
        if r {
            self.next();
        }
        r
    }
    pub fn is_op(&self, o: &str) -> bool {
        matches!(self.peek(), T::Op(p) if *p == o)
    }
    pub fn op(&mut self, o: &str) -> bool {
        let r = self.is_op(o);
        if r {
            self.next();
        }
        r
    }
    pub fn expect_op(&mut self, o: &str) -> R<()> {
        if self.op(o) {
            Ok(())
        } else {
            self.unexpected(&format!("“{o}” expected"))
        }
    }
    pub fn unexpected<X>(&self, what: &str) -> R<X> {
        let p = self.pos();
        let near: String = self.src[p..].chars().take(40).collect();
        let near = if near.trim().is_empty() { "end of statement".into() } else { format!("“{}”", near.trim()) };
        err(E_SYNTAX, format!("Syntax error: {what}, near {near}"))
    }
    /// Name (field, table, alias), whatever the quoting style.
    pub fn name(&mut self) -> R<String> {
        match self.peek().clone() {
            T::Id(s, _) | T::Str(s) => {
                self.next();
                Ok(s)
            }
            T::Num(_) => {
                let t = &self.toks[self.i];
                let s = self.src[t.start..t.end].to_string();
                self.next();
                Ok(s)
            }
            _ => self.unexpected("name expected"),
        }
    }
    pub fn name_list(&mut self) -> R<Vec<String>> {
        let mut v = vec![];
        loop {
            if self.op("*") {
                v.push("*".into());
            } else {
                // Unquoted patterns: Prefix*, *ID
                let st = self.pos();
                v.push(self.name()?);
                if self.is_op("*") && self.pos() == self.toks[self.i - 1].end {
                    self.next();
                    let e = self.toks[self.i - 1].end;
                    *v.last_mut().unwrap() = self.src[st..e].to_string();
                }
            }
            if !self.op(",") {
                return Ok(v);
            }
        }
    }
    /// File path, quoted or not.
    pub fn path(&mut self) -> R<String> {
        if let T::Id(s, true) | T::Str(s) = self.peek().clone() {
            self.next();
            return Ok(s);
        }
        let st = self.pos();
        let rest = &self.src[st..];
        let e = rest.find(|c: char| c.is_whitespace() || matches!(c, ';' | '(' | ',')).unwrap_or(rest.len());
        if e == 0 {
            return self.unexpected("file name expected");
        }
        while self.toks[self.i].start < st + e && !matches!(self.peek(), T::End) {
            self.next();
        }
        Ok(rest[..e].to_string())
    }

    pub fn expr(&mut self) -> R<Expr> {
        self.prec(0)
    }

    fn binop(&self) -> Option<(Op, u8)> {
        Some(match self.peek() {
            T::Op(o) => match *o {
                "=" => (Op::Eq, 4),
                "<>" => (Op::Ne, 4),
                "<" => (Op::Lt, 4),
                "<=" => (Op::Le, 4),
                ">" => (Op::Gt, 4),
                ">=" => (Op::Ge, 4),
                "&" => (Op::Cat, 5),
                "+" => (Op::Add, 6),
                "-" => (Op::Sub, 6),
                "*" => (Op::Mul, 7),
                "/" => (Op::Div, 7),
                "<<" => (Op::Shl, 8),
                ">>" => (Op::Shr, 8),
                _ => return None,
            },
            T::Id(s, false) => match s.to_ascii_lowercase().as_str() {
                "or" => (Op::Or, 1),
                "xor" => (Op::Xor, 1),
                "and" => (Op::And, 2),
                "like" => (Op::Like, 4),
                "precedes" => (Op::Precedes, 4),
                "follows" => (Op::Follows, 4),
                "bitand" => (Op::BitAnd, 8),
                "bitor" => (Op::BitOr, 8),
                "bitxor" => (Op::BitXor, 8),
                _ => return None,
            },
            _ => return None,
        })
    }

    fn prec(&mut self, min: u8) -> R<Expr> {
        let mut l = if self.is_kw("not") && !matches!(self.peek_at(1), T::Op("," | ")") | T::End) {
            self.next();
            Expr::Un(Op::Not, Box::new(self.prec(3)?))
        } else {
            self.unary()?
        };
        while let Some((op, p)) = self.binop() {
            if p < min {
                break;
            }
            self.next();
            let r = self.prec(p + 1)?;
            l = Expr::Bin(op, Box::new(l), Box::new(r));
        }
        Ok(l)
    }

    fn unary(&mut self) -> R<Expr> {
        if self.op("-") {
            return Ok(Expr::Un(Op::Neg, Box::new(self.unary()?)));
        }
        if self.op("+") {
            return Ok(Expr::Un(Op::Pos, Box::new(self.unary()?)));
        }
        if self.is_kw("bitnot") {
            self.next();
            return Ok(Expr::Un(Op::BitNot, Box::new(self.unary()?)));
        }
        match self.peek().clone() {
            T::Num(n) => {
                self.next();
                Ok(Expr::Lit(Value::num(n)))
            }
            T::Str(s) => {
                self.next();
                Ok(Expr::Lit(Value::str(s)))
            }
            T::Op("(") => {
                self.next();
                let e = self.expr()?;
                self.expect_op(")")?;
                Ok(e)
            }
            T::Id(s, q) => {
                self.next();
                if !q && self.is_op("(") {
                    return self.call(s);
                }
                Ok(Expr::Field(s, q))
            }
            _ => self.unexpected("expression expected"),
        }
    }

    fn call(&mut self, name: String) -> R<Expr> {
        self.expect_op("(")?;
        let mut distinct = false;
        loop {
            if self.is_kw("distinct") {
                self.next();
                distinct = true;
            } else if self.is_kw("total") && !matches!(self.peek_at(1), T::Op(_) | T::End) {
                self.next();
            } else {
                break;
            }
        }
        if self.is_op("{") {
            return err(E_SEMANTIC, "Set analysis {<...>} only exists in charts, not in the script");
        }
        let mut args = vec![];
        if !self.is_op(")") {
            loop {
                if self.is_op("*") && name.eq_ignore_ascii_case("count") {
                    self.next();
                    args.push(Expr::Lit(Value::Num(1.0)));
                } else if self.is_op(",") || self.is_op(")") {
                    args.push(Expr::Lit(Value::Null));
                } else {
                    args.push(self.expr()?);
                }
                if !self.op(",") {
                    break;
                }
            }
        }
        self.expect_op(")")?;
        self.next_id += 1;
        Ok(Expr::Call { name: name.to_ascii_lowercase(), args, distinct, id: self.next_id })
    }
}

impl Expr {
    pub fn walk(&self, f: &mut dyn FnMut(&Expr)) {
        f(self);
        match self {
            Expr::Un(_, a) => a.walk(f),
            Expr::Bin(_, a, b) => {
                a.walk(f);
                b.walk(f)
            }
            Expr::Call { args, .. } => args.iter().for_each(|a| a.walk(f)),
            _ => {}
        }
    }
}

pub fn parse_expr(s: &str) -> R<Expr> {
    let mut p = Parser::new(s);
    let e = p.expr()?;
    if !p.at_end() {
        return p.unexpected("end of expression expected");
    }
    Ok(e)
}
