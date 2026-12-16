//! Listing files for Quick Open.

use std::path::{Path, PathBuf};

const MAX_FILES: usize = 20_000;
const MAX_DEPTH: usize = 10;
const SKIP_DIRS: &[&str] = &["target", "node_modules", "build", "dist", "__pycache__", "vendor"];

/// All plain files below `root` (hidden entries and build output skipped),
/// as paths relative to `root`, sorted.
pub fn list(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk(root, root, 0, &mut out);
    out.sort();
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_FILES {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        if ft.is_dir() {
            if !SKIP_DIRS.contains(&name.as_ref()) {
                walk(root, &path, depth + 1, out);
            }
        } else if ft.is_file() {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
        if out.len() >= MAX_FILES {
            return;
        }
    }
}

/// The nearest ancestor of `start` that looks like a project root.
pub fn project_root(start: &Path) -> PathBuf {
    let markers = ["Cargo.toml", "package.json", "go.mod", "pyproject.toml", ".git"];
    let mut cur = Some(start);
    while let Some(d) = cur {
        if markers.iter().any(|m| d.join(m).exists()) {
            return d.to_path_buf();
        }
        cur = d.parent();
    }
    start.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_files_and_skips_hidden_and_target() {
        let dir = std::env::temp_dir().join(format!("kodemill-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("target/debug/x"), "").unwrap();
        std::fs::write(dir.join(".git/HEAD"), "").unwrap();
        let got = list(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(got, vec![PathBuf::from("Cargo.toml"), PathBuf::from("src/main.rs")]);
    }
}
