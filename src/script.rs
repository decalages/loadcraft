//! Splits the script into statements and builds the control blocks.
use crate::value::*;

#[derive(Debug, Clone)]
pub struct Raw {
    pub text: String,
    pub line: usize,
}

#[derive(Debug, Clone)]
pub enum Node {
    Stmt(Raw),
    If(Vec<(Option<Raw>, Vec<Node>)>),
    /// `for v = a to b [step c]`: text after `for`
    For(Raw, Vec<Node>),
    ForEach(Raw, Vec<Node>),
    Do { pre: Option<Raw>, post: Option<Raw>, body: Vec<Node> },
    Switch(Raw, Vec<(Option<Raw>, Vec<Node>)>),
    Sub(Raw, Vec<Node>),
    Call(Raw),
    /// `script`, `sub`, `for` or `do`, with an optional when/unless clause
    Exit(String, Raw),
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

const CONTROL: &[&str] = &[
    "if", "elseif", "else", "end", "endif", "endsub", "endswitch", "for", "next", "do", "loop", "exit", "sub", "call",
    "switch", "case", "default",
];

struct Splitter {
    c: Vec<char>,
    i: usize,
    line: usize,
    strip: bool,
}

impl Splitter {
    fn adv(&mut self) -> char {
        let ch = self.c[self.i];
        if ch == '\n' {
            self.line += 1;
        }
        self.i += 1;
        ch
    }
    fn at(&self, o: usize) -> char {
        self.c.get(self.i + o).copied().unwrap_or('\0')
    }
    /// Skips a comment if there is one. `out` is used to recognise “lib://”.
    fn comment(&mut self, out: &str) -> bool {
        if self.at(0) == '/' && self.at(1) == '*' {
            let hint = !self.strip && !out.trim().is_empty();
            if hint {
                return false;
            }
            self.i += 2;
            while self.i < self.c.len() && !(self.at(0) == '*' && self.at(1) == '/') {
                self.adv();
            }
            self.i = (self.i + 2).min(self.c.len());
            return true;
        }
        if self.at(0) == '/' && self.at(1) == '/' {
            if let Some(o) = out.strip_suffix(':') {
                let w: String = o.chars().rev().take_while(|c| c.is_alphabetic()).collect::<String>().chars().rev().collect();
                if ["http", "https", "ftp", "lib", "file", "sqlite", "mysql"].contains(&w.to_lowercase().as_str()) {
                    return false;
                }
            }
            while self.i < self.c.len() && self.at(0) != '\n' {
                self.i += 1;
            }
            return true;
        }
        false
    }
    fn quoted(&mut self, out: &mut String) -> R<()> {
        let line = self.line;
        let q = self.adv();
        out.push(q);
        let close = if q == '[' { ']' } else { q };
        loop {
            if self.i >= self.c.len() {
                return err(E_SYNTAX, format!("Line {line}: “{q}” opened but never closed"));
            }
            let d = self.adv();
            out.push(d);
            if d == close {
                if self.at(0) == close {
                    out.push(self.adv());
                    continue;
                }
                return Ok(());
            }
        }
    }
    /// Copies a whole $( ... ) expansion.
    fn dollar(&mut self, out: &mut String) {
        let mut depth = 0;
        while self.i < self.c.len() {
            let d = self.adv();
            out.push(d);
            if d == '(' {
                depth += 1
            } else if d == ')' {
                depth -= 1;
                if depth == 0 {
                    return;
                }
            }
        }
    }
    fn word(&self, mut p: usize) -> (String, usize) {
        let st = p;
        while p < self.c.len() && is_word(self.c[p]) {
            p += 1;
        }
        (self.c[st..p].iter().collect::<String>().to_lowercase(), p)
    }
    fn skip_blank(&self, mut p: usize) -> usize {
        while p < self.c.len() && matches!(self.c[p], ' ' | '\t' | '\r') {
            p += 1;
        }
        p
    }

    fn next(&mut self) -> R<Option<(Raw, Option<String>)>> {
        loop {
            if self.i >= self.c.len() {
                return Ok(None);
            }
            if self.at(0).is_whitespace() || self.at(0) == ';' || self.at(0) == '\u{feff}' {
                self.adv();
            } else if !self.comment("") {
                break;
            }
        }
        let line = self.line;
        let mut out = String::new();
        let (w, e) = self.word(self.i);
        let after = self.skip_blank(e);
        let ac = self.c.get(after).copied().unwrap_or('\n');
        let label = ac == ':' && !matches!(self.c.get(after + 1), Some('/' | '\\'));
        let assign = ac == '=';

        if self.at(0) == '$' && self.at(1) == '(' {
            let head: String = self.c[self.i..].iter().take(20).collect::<String>().to_lowercase().replace(' ', "");
            if head.starts_with("$(include=") || head.starts_with("$(must_include=") {
                self.dollar(&mut out);
                return Ok(Some((Raw { text: out, line }, None)));
            }
        }
        if !label && !assign && CONTROL.contains(&w.as_str()) {
            let ends_here = matches!(ac, '\n' | ';') || (ac == '/' && matches!(self.c.get(after + 1), Some('/' | '*')));
            let mut kw = w.clone();
            let mut is_ctl = true;
            match w.as_str() {
                "default" | "loop" if !ends_here && w == "default" => is_ctl = false,
                "else" => {
                    let (w2, e2) = self.word(after);
                    self.i = e;
                    if w2 == "if" {
                        kw = "elseif".into();
                        self.i = e2;
                    }
                }
                "end" => {
                    let (w2, e2) = self.word(after);
                    if ["if", "sub", "switch"].contains(&w2.as_str()) {
                        kw = format!("end{w2}");
                        self.i = e2;
                    } else {
                        is_ctl = false
                    }
                }
                _ => self.i = e,
            }
            if is_ctl {
                if kw == "default" {
                    self.i = e;
                }
                if kw == "else" {
                    return Ok(Some((Raw { text: out, line }, Some(kw))));
                }
                let until_then = kw == "if" || kw == "elseif";
                let mut depth = 0i32;
                while self.i < self.c.len() {
                    let ch = self.at(0);
                    if ch == ';' && depth <= 0 || (ch == '\n' && depth <= 0 && !until_then) {
                        if until_then {
                            return err(E_SYNTAX, format!("Line {line}: THEN missing after IF"));
                        }
                        self.adv();
                        break;
                    }
                    if self.comment(&out) {
                        continue;
                    }
                    if until_then && depth <= 0 && is_word(ch) && !out.ends_with(is_word) {
                        let (t, te) = self.word(self.i);
                        if t == "then" {
                            self.i = te;
                            return Ok(Some((Raw { text: out, line }, Some(kw))));
                        }
                    }
                    match ch {
                        '\'' | '"' | '[' | '`' => {
                            self.quoted(&mut out)?;
                            continue;
                        }
                        '$' if self.at(1) == '(' => {
                            self.dollar(&mut out);
                            continue;
                        }
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    let d = self.adv();
                    out.push(d);
                }
                if until_then {
                    return err(E_SYNTAX, format!("Line {line}: THEN missing after IF"));
                }
                return Ok(Some((Raw { text: out.trim().to_string(), line }, Some(kw))));
            }
        }
        // TRACE and REM: free text, apostrophes do not open a string there.
        if !label && !assign && (w == "rem" || w == "trace") {
            while self.i < self.c.len() && self.at(0) != ';' {
                if self.at(0) == '$' && self.at(1) == '(' {
                    self.dollar(&mut out);
                } else {
                    let d = self.adv();
                    out.push(d);
                }
            }
            return Ok(Some((Raw { text: out, line }, None)));
        }
        let bare_assign = assign && !w.is_empty();
        let mut depth = 0i32;
        while self.i < self.c.len() {
            let ch = self.at(0);
            if ch == ';' {
                self.adv();
                break;
            }
            if self.comment(&out) {
                out.push(' ');
                continue;
            }
            if ch == '\n' && bare_assign && depth <= 0 {
                // “a = a + 1” without a semicolon: ends at the line break if the expression is complete.
                let t = out.trim_end();
                let mut p = self.i;
                while p < self.c.len() && self.c[p].is_whitespace() {
                    p += 1;
                }
                let nx = self.c.get(p).copied().unwrap_or(';');
                if !t.ends_with(['=', '+', '-', '*', '/', '&', ',', '(', '<', '>']) && !"+-*/&,)<>=;".contains(nx) {
                    self.adv();
                    break;
                }
            }
            match ch {
                '\'' | '"' | '[' | '`' => {
                    self.quoted(&mut out)?;
                    continue;
                }
                '$' if self.at(1) == '(' => {
                    self.dollar(&mut out);
                    continue;
                }
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            let d = self.adv();
            out.push(d);
        }
        Ok(Some((Raw { text: out.trim().to_string(), line }, None)))
    }
}

pub fn parse_script(text: &str, strip_comments: bool) -> R<Vec<Node>> {
    let mut s = Splitter { c: text.replace("\r\n", "\n").chars().collect(), i: 0, line: 1, strip: strip_comments };
    let mut items = vec![];
    while let Some(x) = s.next()? {
        items.push(x);
    }
    let mut i = 0;
    let (nodes, stop) = block(&items, &mut i, &[])?;
    debug_assert!(stop.is_none());
    Ok(nodes)
}

type Item = (Raw, Option<String>);

fn block(it: &[Item], i: &mut usize, stops: &[&str]) -> R<(Vec<Node>, Option<(String, Raw)>)> {
    let mut v = vec![];
    while *i < it.len() {
        let (raw, kw) = &it[*i];
        let Some(k) = kw else {
            v.push(Node::Stmt(raw.clone()));
            *i += 1;
            continue;
        };
        if stops.contains(&k.as_str()) {
            *i += 1;
            return Ok((v, Some((k.clone(), raw.clone()))));
        }
        *i += 1;
        let open = raw.clone();
        let close = |r: Option<(String, Raw)>, what: &str| -> R<(String, Raw)> {
            r.ok_or(QErr { code: E_SYNTAX, msg: format!("Line {}: {what}", open.line) })
        };
        match k.as_str() {
            "if" => {
                let mut arms = vec![];
                let mut cond = Some(raw.clone());
                loop {
                    let (b, st) = block(it, i, &["elseif", "else", "endif"])?;
                    arms.push((cond.clone(), b));
                    let (k, r) = close(st, "IF without END IF")?;
                    match k.as_str() {
                        "elseif" => cond = Some(r),
                        "else" => cond = None,
                        _ => break,
                    }
                }
                v.push(Node::If(arms));
            }
            "for" => {
                let (b, st) = block(it, i, &["next"])?;
                close(st, "FOR without NEXT")?;
                let low = raw.text.to_lowercase();
                if low.starts_with("each") && !low.chars().nth(4).is_some_and(is_word) {
                    v.push(Node::ForEach(Raw { text: raw.text[4..].trim().into(), line: raw.line }, b));
                } else {
                    v.push(Node::For(raw.clone(), b));
                }
            }
            "do" => {
                let (b, st) = block(it, i, &["loop"])?;
                let (_, r) = close(st, "DO without LOOP")?;
                let opt = |r: Raw| (!r.text.trim().is_empty()).then_some(r);
                v.push(Node::Do { pre: opt(raw.clone()), post: opt(r), body: b });
            }
            "switch" => {
                let (_, mut st) = block(it, i, &["case", "default", "endswitch"])?;
                let mut arms = vec![];
                loop {
                    let (k, r) = close(st, "SWITCH without END SWITCH")?;
                    if k == "endswitch" {
                        break;
                    }
                    let (b, s2) = block(it, i, &["case", "default", "endswitch"])?;
                    arms.push(((k == "case").then_some(r), b));
                    st = s2;
                }
                v.push(Node::Switch(raw.clone(), arms));
            }
            "sub" => {
                let (b, st) = block(it, i, &["endsub"])?;
                close(st, "SUB without END SUB")?;
                v.push(Node::Sub(raw.clone(), b));
            }
            "call" => v.push(Node::Call(raw.clone())),
            "exit" => {
                let t = raw.text.trim();
                let e = t.find(|c: char| !c.is_alphabetic()).unwrap_or(t.len());
                let what = t[..e].to_lowercase();
                if !["script", "sub", "for", "do"].contains(&what.as_str()) {
                    return err(E_SYNTAX, format!("Line {}: unknown EXIT {t}", raw.line));
                }
                v.push(Node::Exit(what, Raw { text: t[e..].trim().into(), line: raw.line }));
            }
            other => {
                return err(E_SYNTAX, format!("Line {}: unexpected {} (block not open)", raw.line, other.to_uppercase()))
            }
        }
    }
    Ok((v, None))
}
