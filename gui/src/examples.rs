//! Example scripts shipped with loadcraft, offered in the “Examples” menu.
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Example {
    pub title: String,
    pub path: PathBuf,
}

/// Examples: next to the program, otherwise those of the project that built it.
/// (Cargo itself creates an empty `examples` folder next to the program.)
pub fn find() -> Vec<Example> {
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("examples")));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples");
    [beside, Some(source)]
        .into_iter()
        .flatten()
        .map(|d| list(&d.canonicalize().unwrap_or(d)))
        .find(|l| !l.is_empty())
        .unwrap_or_default()
}

/// Examples sorted by title. The title is the start of the first line, “// Title: description”;
/// a script without such a title (a file included by the others) is not offered.
pub fn list(dir: &Path) -> Vec<Example> {
    let mut l: Vec<Example> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("qvs")))
        .filter_map(|path| {
            let text = loadcraft::job::read_script(&path).ok()?.0;
            let line = text.lines().next()?.trim().strip_prefix("//")?;
            let (title, _) = line.split_once(": ")?;
            Some(Example { title: crate::i18n::tr_owned(title.trim()), path })
        })
        .collect();
    l.sort_by_key(|e| sort_key(&e.title));
    l
}

/// Sort key ignoring case and accents: “Équipes” before “Ventes”
fn sort_key(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn project_examples() {
        let l = super::find();
        let t: Vec<&str> = l.iter().map(|e| e.title.as_str()).collect();
        assert!(t.contains(&"Calendar") && t.contains(&"Sales"), "{t:?}");
        assert!(l.iter().all(|e| !e.path.ends_with("common.qvs") && !e.path.to_string_lossy().contains("..")));
        assert!(super::sort_key("Équipes") < super::sort_key("Ventes"));
    }
}
