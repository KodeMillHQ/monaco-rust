//! Language id -> language server lookup, and a small `which`.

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
}

impl ServerTemplate {
    /// Binds the template to a workspace root.
    pub fn with_root(self, root: PathBuf) -> ServerSpec {
        ServerSpec {
            command: self.command,
            args: self.args,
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

/// Candidate servers for a language, most preferred first.
fn candidates(language_id: &str) -> Vec<(&'static str, &'static [&'static str])> {
    match language_id {
        "rust" => vec![("rust-analyzer", &[])],
        "typescript" | "javascript" | "typescriptreact" | "javascriptreact" => {
            vec![("typescript-language-server", &["--stdio"])]
        }
        "python" => vec![("pyright-langserver", &["--stdio"]), ("pylsp", &[])],
        "go" => vec![("gopls", &[])],
        "json" | "jsonc" => vec![("vscode-json-language-server", &["--stdio"])],
        _ => vec![],
    }
}

/// Like [`server_for_language`] but with an injectable executable check
/// (`found(name)`), so the mapping can be tested without touching `PATH`.
pub fn server_for_language_with(
    language_id: &str,
    found: &dyn Fn(&str) -> bool,
) -> Option<ServerTemplate> {
    candidates(language_id)
        .into_iter()
        .find(|(cmd, _)| found(cmd))
        .map(|(cmd, args)| ServerTemplate {
            command: cmd.to_owned(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
        })
}

/// Language server for a Monaco-style language id, if its executable is on
/// `PATH`:
///
/// * `rust` -> `rust-analyzer`
/// * `typescript`/`javascript` (and `*react`) -> `typescript-language-server --stdio`
/// * `python` -> `pyright-langserver --stdio`, falling back to `pylsp`
/// * `go` -> `gopls`
/// * `json`/`jsonc` -> `vscode-json-language-server --stdio`
pub fn server_for_language(language_id: &str) -> Option<ServerTemplate> {
    server_for_language_with(language_id, &|name| which(name).is_some())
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
    fn mapping_with_everything_installed() {
        let all = |_: &str| true;
        let t = |l: &str| server_for_language_with(l, &all).map(|t| (t.command, t.args));
        assert_eq!(t("rust"), Some(("rust-analyzer".into(), vec![])));
        assert_eq!(
            t("typescript"),
            Some(("typescript-language-server".into(), vec!["--stdio".into()]))
        );
        assert_eq!(t("javascript"), t("typescript"));
        assert_eq!(t("python"), Some(("pyright-langserver".into(), vec!["--stdio".into()])));
        assert_eq!(t("go"), Some(("gopls".into(), vec![])));
        assert_eq!(
            t("json"),
            Some(("vscode-json-language-server".into(), vec!["--stdio".into()]))
        );
        assert_eq!(t("cobol"), None);
    }

    #[test]
    fn python_falls_back_to_pylsp_and_missing_gives_none() {
        let only_pylsp = |n: &str| n == "pylsp";
        let t = server_for_language_with("python", &only_pylsp).unwrap();
        assert_eq!((t.command.as_str(), t.args.len()), ("pylsp", 0));
        let none = |_: &str| false;
        assert!(server_for_language_with("rust", &none).is_none());
        assert!(server_for_language_with("python", &none).is_none());
    }

    #[test]
    fn template_with_root() {
        let t = ServerTemplate { command: "x".into(), args: vec!["a".into()] };
        let s = t.with_root(PathBuf::from("/r"));
        assert_eq!((s.command.as_str(), s.root.as_path()), ("x", Path::new("/r")));
    }
}
