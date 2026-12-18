//! Qlik path resolution: lib://Connection/..., C:\..., relative paths, wildcards.
use crate::eval::wild;
use crate::value::*;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Resolver {
    /// Working directory (the script's folder by default)
    pub base: PathBuf,
    /// Current DIRECTORY
    pub dir: PathBuf,
    pub libs: Vec<(String, PathBuf)>,
    /// Prefixes to replace, e.g. `C:\Qlik` -> `./qlik`
    pub maps: Vec<(String, PathBuf)>,
    /// If set, no file outside this folder is read or written
    pub root: Option<PathBuf>,
}

/// Is `p` (existing or not) inside `root`? Symbolic links and `..` are resolved.
pub fn inside(root: &Path, p: &Path) -> bool {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let Some(existing) = abs.ancestors().find(|a| a.exists()) else { return false };
    let rest = abs.strip_prefix(existing).unwrap_or(Path::new(""));
    if rest.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return false;
    }
    let (Ok(real), Ok(root)) = (existing.canonicalize(), root.canonicalize()) else { return false };
    real.join(rest).starts_with(root)
}

/// Error if `p` leaves the allowed folder
pub fn confine(root: Option<&Path>, p: &Path, raw: &str) -> R<()> {
    match root {
        Some(r) if !inside(r, p) => err(E_FILE, format!("Access denied: “{raw}” is outside the allowed folder {}", r.display())),
        _ => Ok(()),
    }
}

fn strip_prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    let h = s.get(..p.len())?;
    h.eq_ignore_ascii_case(p).then(|| &s[p.len()..])
}

impl Resolver {
    pub fn resolve(&self, raw: &str) -> R<PathBuf> {
        let p = self.locate(raw)?;
        confine(self.root.as_deref(), &p, raw)?;
        Ok(p)
    }

    fn locate(&self, raw: &str) -> R<PathBuf> {
        let p = raw.trim().replace('\\', "/");
        if let Some(r) = strip_prefix_ci(&p, "lib://") {
            let (lib, rest) = r.split_once('/').unwrap_or((r, ""));
            // Qlik Cloud: lib://Space:Connection/...
            let short = lib.rsplit(':').next().unwrap_or(lib);
            let hit = self.libs.iter().find(|l| l.0.eq_ignore_ascii_case(lib) || l.0.eq_ignore_ascii_case(short));
            let root = match hit {
                Some(l) => l.1.clone(),
                None if self.base.join(short).is_dir() => self.base.join(short),
                None => self.base.clone(),
            };
            return Ok(fix_case(&root.join(rest.trim_start_matches('/'))));
        }
        for u in ["http://", "https://", "ftp://"] {
            if strip_prefix_ci(&p, u).is_some() {
                return err(E_FILE, format!("Unsupported web source: {raw}. Download the file and map it with --path"));
            }
        }
        for (from, to) in &self.maps {
            if let Some(rest) = strip_prefix_ci(&p, from.replace('\\', "/").trim_end_matches('/')) {
                if rest.is_empty() || rest.starts_with('/') {
                    return Ok(fix_case(&to.join(rest.trim_start_matches('/'))));
                }
            }
        }
        let b = p.as_bytes();
        if b.len() > 2 && b[1] == b':' && b[0].is_ascii_alphabetic() && !cfg!(windows) {
            return err(E_FILE, format!("Windows path “{raw}”: map it to a local folder, e.g. --path '{}=./folder'", &raw.trim()[..2]));
        }
        Ok(fix_case(&self.dir.join(&p)))
    }

    /// Expands * and ?; returns (path as written, real path), sorted.
    pub fn glob(&self, raw: &str, dirs: bool) -> R<Vec<(String, PathBuf)>> {
        let cut = raw.rfind(['/', '\\']).map_or(0, |i| i + 1);
        let (head, mask) = raw.split_at(cut);
        if !raw.contains(['*', '?']) && !dirs {
            let p = self.resolve(raw)?;
            return Ok(if p.is_file() { vec![(raw.to_string(), p)] } else { vec![] });
        }
        if head.contains(['*', '?']) {
            return err(E_FILE, format!("Wildcard not supported in a folder name: {raw}"));
        }
        let d = if head.is_empty() { self.dir.clone() } else { self.resolve(head)? };
        confine(self.root.as_deref(), &d, raw)?;
        let Ok(rd) = std::fs::read_dir(&d) else { return Ok(vec![]) };
        let mut v: Vec<(String, PathBuf)> = rd
            .flatten()
            .filter(|e| e.path().is_dir() == dirs)
            .map(|e| (e.file_name().to_string_lossy().to_string(), e.path()))
            .filter(|(n, _)| !n.starts_with('.') && wild(n, if mask.is_empty() { "*" } else { mask }))
            .map(|(n, p)| (format!("{head}{n}"), p))
            .collect();
        v.sort();
        Ok(v)
    }
}

/// Qlik scripts come from Windows: finds the file when only the case differs.
fn fix_case(p: &Path) -> PathBuf {
    if p.exists() {
        return p.to_path_buf();
    }
    let mut out = PathBuf::new();
    for c in p.components() {
        let next = out.join(c);
        if next.exists() || !matches!(c, std::path::Component::Normal(_)) {
            out = next;
            continue;
        }
        let want = c.as_os_str().to_string_lossy().to_lowercase();
        let dir = if out.as_os_str().is_empty() { Path::new(".") } else { &out };
        let hit = std::fs::read_dir(dir)
            .ok()
            .and_then(|rd| rd.flatten().find(|e| e.file_name().to_string_lossy().to_lowercase() == want))
            .map(|e| out.join(e.file_name()));
        out = hit.unwrap_or(next);
    }
    out
}
