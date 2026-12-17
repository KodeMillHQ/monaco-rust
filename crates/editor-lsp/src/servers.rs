//! A server command line, and a small `which`. Where servers are found is in `tools`.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::client::ServerSpec;

/// A server command line without a workspace root; turn it into a
/// [`ServerSpec`] with [`ServerTemplate::with_root`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTemplate {
    /// Executable name (resolved through `PATH` when spawned).
    pub command: String,
    /// Command line arguments.
    pub args: Vec<String>,
    /// Environment variables to set for the server (e.g. `JAVA_HOME`).
    pub env: Vec<(String, String)>,
}

impl ServerTemplate {
    /// Binds the template to a workspace root.
    pub fn with_root(self, root: PathBuf) -> ServerSpec {
        ServerSpec {
            command: self.command,
            args: self.args,
            env: self.env,
            root,
        }
    }
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(md) = std::fs::metadata(p) else {
        return false;
    };
    if !md.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        md.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Finds `name` in the directories of `path_var` (a `PATH`-style list).
/// A name containing a path separator is checked as-is.
pub fn which_in(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.contains('/') || (cfg!(windows) && name.contains('\\')) {
        let p = PathBuf::from(name);
        return is_executable_file(&p).then_some(p);
    }
    let exts: Vec<String> = if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into());
        std::iter::once(String::new())
            .chain(pathext.split(';').map(str::to_owned))
            .collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in &exts {
            let cand = dir.join(format!("{name}{ext}"));
            if is_executable_file(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// Finds an executable on the process's `PATH`.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    which_in(name, &path)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("editor-lsp-which-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn make(dir: &Path, name: &str, mode: u32) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    }

    #[test]
    fn which_finds_executable_in_path_order() {
        let a = tmpdir("a");
        let b = tmpdir("b");
        make(&a, "tool", 0o644); // not executable: skipped
        let want = make(&b, "tool", 0o755);
        let path = std::env::join_paths([&a, &b]).unwrap();
        assert_eq!(which_in("tool", &path), Some(want));
        assert_eq!(which_in("absent", &path), None);
        assert_eq!(which_in("", &path), None);
    }

    #[test]
    fn which_ignores_directories_and_handles_explicit_paths() {
        let a = tmpdir("c");
        std::fs::create_dir(a.join("dirtool")).unwrap();
        let path = std::env::join_paths([&a]).unwrap();
        assert_eq!(which_in("dirtool", &path), None);
        let exe = make(&a, "exe", 0o755);
        assert_eq!(which_in(exe.to_str().unwrap(), OsStr::new("")), Some(exe));
    }

    #[test]
    fn template_with_root() {
        let t = ServerTemplate { command: "x".into(), args: vec!["a".into()], env: vec![("K".into(), "V".into())] };
        let s = t.with_root(PathBuf::from("/r"));
        assert_eq!((s.command.as_str(), s.root.as_path()), ("x", Path::new("/r")));
        assert_eq!(s.env, [("K".to_string(), "V".to_string())]);
    }
}
