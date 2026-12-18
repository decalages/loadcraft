//! Qlik script highlighting, plugged into the editor as a language parser.
use gpui_kit::component::input::{EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Keyword,
    Function,
    Text,
    Number,
    Comment,
    Field,
    Variable,
}

impl Kind {
    /// Style name in the editor theme
    fn style(self) -> &'static str {
        match self {
            Kind::Keyword => "keyword",
            Kind::Function => "function",
            Kind::Text => "string",
            Kind::Number => "number",
            Kind::Comment => "comment",
            Kind::Field => "property",
            Kind::Variable => "variable.special",
        }
    }
}

const KEYWORDS: &str = " add alias and as asc autogenerate autonumber bitand bitnot bitor bitxor buffer by call case comment concatenate \
connect crosstable custom date default desc directory disconnect distinct do drop each else elseif end endif endsub endswitch execute exit \
field fields first follows for from from_field generic group hierarchy hierarchybelongsto if in inline inner inputfield intervalmatch into \
is join keep left let lib like load loop map mapping merge next no noconcatenate not nullasvalue nullasnull on only or order outer precedes \
qualify rem rename replace resident right sample script section select semantic set sleep sql step store sub switch table tables tag then to \
trace unless unmap unqualify until using when where while with xor ";

/// Splits the text into coloured spans (byte positions, ascending order).
pub fn scan(s: &str) -> Vec<(Range<usize>, Kind)> {
    let b = s.as_bytes();
    let until = |from: usize, end: &str| s[from..].find(end).map_or(s.len(), |p| from + p + end.len());
    let mut out: Vec<(Range<usize>, Kind)> = vec![];
    let mut i = 0;
    // Start of a statement: there, REM is a comment and TRACE takes free text
    let mut start = true;
    while i < b.len() {
        let c = b[i];
        let from = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // “lib://” and “http://” are not comments
        if s[i..].starts_with("//") && (i == 0 || b[i - 1] != b':') {
            i = s[i..].find('\n').map_or(s.len(), |p| i + p);
            out.push((from..i, Kind::Comment));
            continue;
        }
        if s[i..].starts_with("/*") {
            i = until(i + 2, "*/");
            out.push((from..i, Kind::Comment));
            continue;
        }
        if s[i..].starts_with("$(") {
            let mut depth = 0;
            while i < b.len() {
                match b[i] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                i += 1;
                if depth == 0 && i > from + 1 {
                    break;
                }
            }
            out.push((from..i, Kind::Variable));
            start = false;
            continue;
        }
        match c {
            b'\'' => {
                i = until(i + 1, "'");
                out.push((from..i, Kind::Text));
            }
            b'"' => {
                i = until(i + 1, "\"");
                out.push((from..i, Kind::Field));
            }
            b'[' => {
                i = until(i + 1, "]");
                // The content of an INLINE or a FROM is data, not a field
                let data = out.last().is_some_and(|(r, k)| {
                    *k == Kind::Keyword && ["inline", "from", "into"].contains(&s[r.clone()].to_lowercase().as_str())
                });
                out.push((from..i, if data { Kind::Text } else { Kind::Field }));
            }
            b'0'..=b'9' => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                    i += 1;
                }
                out.push((from..i, Kind::Number));
            }
            _ if c.is_ascii_alphabetic() || c == b'_' || c == b'@' || c >= 0x80 => {
                while i < b.len() && (b[i].is_ascii_alphanumeric() || matches!(b[i], b'_' | b'.' | b'@' | b'#') || b[i] >= 0x80) {
                    i += 1;
                }
                let w = s[from..i].to_lowercase();
                let free = start && (w == "rem" || w == "trace");
                let call = s[i..].trim_start().starts_with('(');
                if free {
                    let end = s[i..].find(';').map_or(s.len(), |p| i + p);
                    if w == "rem" {
                        out.push((from..end, Kind::Comment));
                    } else {
                        out.push((from..i, Kind::Keyword));
                        out.push((i..end, Kind::Text));
                    }
                    i = end;
                } else if call && loadcraft::is_function(&w) && !matches!(w.as_str(), "left" | "right") {
                    out.push((from..i, Kind::Function));
                } else if KEYWORDS.contains(&format!(" {w} ")) {
                    out.push((from..i, Kind::Keyword));
                }
            }
            b';' => {
                i += 1;
                start = true;
                continue;
            }
            _ => i += 1,
        }
        start = false;
    }
    out
}

#[derive(Default)]
pub struct QlikHighlighter(Vec<(Range<usize>, Kind)>);

impl InputHighlighter for QlikHighlighter {
    fn language(&self) -> SharedString {
        "qlik".into()
    }
    fn update(&mut self, _: Option<InputEdit>, text: &Rope, _: bool, _: &mut Window, _: &mut Context<EditorState>) {
        self.0 = scan(&text.to_string());
    }
    fn update_batch(&mut self, edits: &[(InputEdit, Rope)], folding: bool, w: &mut Window, cx: &mut Context<EditorState>) {
        if let Some((_, text)) = edits.last() {
            self.update(None, text, folding, w, cx);
        }
    }
    fn styles(&self, range: &Range<usize>, theme: &dyn HighlightStyleResolver) -> Vec<(Range<usize>, HighlightStyle)> {
        cover(&self.0, range).into_iter().map(|(r, k)| (r, k.and_then(|k| theme.style(k.style())).unwrap_or_default())).collect()
    }
    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        vec![]
    }
}

/// Spans covering exactly `range`, including uncoloured text.
fn cover(spans: &[(Range<usize>, Kind)], range: &Range<usize>) -> Vec<(Range<usize>, Option<Kind>)> {
    let mut out = vec![];
    let mut at = range.start;
    let first = spans.partition_point(|(r, _)| r.end <= range.start);
    for (r, k) in spans[first..].iter().take_while(|(r, _)| r.start < range.end) {
        let (a, b) = (r.start.max(at), r.end.min(range.end));
        if a > at {
            out.push((at..a, None));
        }
        if b > a {
            out.push((a..b, Some(*k)));
            at = b;
        }
    }
    if at < range.end {
        out.push((at..range.end, None));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(s: &str) -> Vec<(&str, Kind)> {
        scan(s).into_iter().map(|(r, k)| (&s[r], k)).collect()
    }

    #[test]
    fn splitting() {
        use Kind::*;
        assert_eq!(
            kinds("T: LOAD [a b], Sum(x) as \"y\" FROM [lib://D/é.csv]; // end"),
            [("LOAD", Keyword), ("[a b]", Field), ("Sum", Function), ("as", Keyword), ("\"y\"", Field), ("FROM", Keyword), ("[lib://D/é.csv]", Text), ("// end", Comment)]
        );
        assert_eq!(kinds("REM it's; SET p = lib://x; LET a=$(=f(1))+'b';"), [
            ("REM it's", Comment), ("SET", Keyword), ("lib", Keyword), ("LET", Keyword), ("$(=f(1))", Variable), ("'b'", Text)
        ]);
        // Unterminated texts while typing
        for s in ["'", "[", "\"a", "/*", "$(", "$(a", "é'à", "rem"] {
            assert_eq!(scan(s).last().unwrap().0.end, s.len(), "{s}");
        }
    }

    #[test]
    fn covering() {
        let z = scan("LET a = 'x';");
        let c = cover(&z, &(1..12));
        assert_eq!(c, [(1..3, Some(Kind::Keyword)), (3..8, None), (8..11, Some(Kind::Text)), (11..12, None)]);
        assert_eq!(cover(&z, &(4..6)), [(4..6, None)]);
        assert_eq!(cover(&z, &(12..12)), []);
    }
}
