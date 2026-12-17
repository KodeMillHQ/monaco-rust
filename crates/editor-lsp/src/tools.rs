//! Language servers that live in the Kodemill editor's tools folder.
//!
//! The folder is fixed: `~/.local/share/kodemill-editor/tools`. There is no
//! setting, flag or environment variable that points somewhere else, on
//! purpose (not even `XDG_DATA_HOME`). Servers are never looked up on `PATH`.
//!
//! Layout (one directory per server id under `servers/`, Java runtimes under
//! `runtimes/`, versions in `manifest.json`):
//!
//! | language id | server id | what runs |
//! |---|---|---|
//! | `rust` | `rust` | `servers/rust/rust-analyzer` |
//! | `go` | `go` | `servers/go/gopls` |
//! | `python` | `python` | `node servers/python/node_modules/.bin/pyright-langserver --stdio` |
//! | `typescript`, `javascript` (and `*react`) | `typescript` | `node …/typescript-language-server --stdio` (needs `typescript` installed beside it) |
//! | `json`, `jsonc` | `json` | `node …/vscode-json-language-server --stdio` |
//! | `shellscript` | `shell` | `node …/bash-language-server start` |
//! | `yaml` | `yaml` | `node …/yaml-language-server --stdio` |
//! | `dockerfile` | `dockerfile` | `node …/docker-langserver --stdio` |
//! | `csharp` | `csharp` | `servers/csharp/csharp-ls` |
//! | `terraform` | `terraform` | `servers/terraform/terraform-ls serve` |
//! | `dart` | `dart` | `servers/dart/dart-sdk/bin/dart language-server` |
//! | `kotlin` | `kotlin` | `servers/kotlin/server/bin/kotlin-language-server` (needs the Java runtime) |
//! | `java` | `java` | `runtimes/javaN/bin/java -jar …equinox.launcher… ` (jdtls) |
//!
//! The Node-based servers need a `node` executable, which the folder does not
//! contain; it is taken from `PATH`.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::servers::{ServerTemplate, which};

/// The tools folder, relative to the home directory.
pub const TOOLS_RELATIVE: &str = ".local/share/kodemill-editor/tools";
/// This editor's own state (never the Electron app's folders).
const STATE_RELATIVE: &str = ".local/share/kodemill-editor-rust";

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// The fixed tools folder (`$HOME/.local/share/kodemill-editor/tools`).
pub fn tools_dir() -> Option<PathBuf> {
    home().map(|h| h.join(TOOLS_RELATIVE))
}

/// Why no server could be started for a language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsError {
    /// The tools folder has no server for this language id.
    NoServerFor(String),
    /// `HOME` is not set, so the folder cannot be located.
    NoToolsDir,
    /// The server is not installed in the tools folder.
    NotInstalled {
        /// Server id (`rust`, `python`, …).
        server: &'static str,
    },
    /// The server runs on Node and no `node` is on `PATH`.
    NeedsNode {
        /// Server id.
        server: &'static str,
    },
    /// Part of the install is missing (a Java runtime, a launcher jar).
    Incomplete {
        /// Server id.
        server: &'static str,
        /// What is missing.
        what: &'static str,
    },
}

impl fmt::Display for ToolsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolsError::NoServerFor(l) => write!(f, "no server for {l} in the tools folder"),
            ToolsError::NoToolsDir => write!(f, "tools folder not found (HOME is not set)"),
            ToolsError::NotInstalled { server } => write!(f, "{server} server is not installed in the tools folder"),
            ToolsError::NeedsNode { server } => write!(f, "{server} server needs node on PATH"),
            ToolsError::Incomplete { server, what } => write!(f, "{server} server install is incomplete ({what} missing)"),
        }
    }
}

impl std::error::Error for ToolsError {}

/// The server id (directory under `servers/`) for an LSP language id.
pub fn server_id(language_id: &str) -> Option<&'static str> {
    Some(match language_id {
        "rust" => "rust",
        "go" => "go",
        "python" => "python",
        "shellscript" | "shell" | "bash" | "sh" => "shell",
        "typescript" | "javascript" | "typescriptreact" | "javascriptreact" => "typescript",
        "json" | "jsonc" => "json",
        "yaml" => "yaml",
        "dockerfile" => "dockerfile",
        "csharp" => "csharp",
        "terraform" => "terraform",
        "dart" => "dart",
        "kotlin" => "kotlin",
        "java" => "java",
        _ => return None,
    })
}

/// How to start the server for `language_id` from the fixed tools folder,
/// for a project at `root`.
pub fn server_for_language(language_id: &str, root: &Path) -> Result<ServerTemplate, ToolsError> {
    let home = home().ok_or(ToolsError::NoToolsDir)?;
    let tools = home.join(TOOLS_RELATIVE);
    let state = home.join(STATE_RELATIVE);
    let node = which("node");
    resolve_in(&tools, &state, node.as_deref(), language_id, root)
}

fn is_file(p: &Path) -> bool {
    p.is_file()
}

fn manifest_java(tools: &Path, server: &str) -> Option<u32> {
    let text = std::fs::read_to_string(tools.join("manifest.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["servers"][server]["extra"]["java"].as_str()?.parse().ok()
}

fn highest_runtime(tools: &Path) -> Option<u32> {
    std::fs::read_dir(tools.join("runtimes"))
        .ok()?
        .filter_map(|e| e.ok()?.file_name().to_str()?.strip_prefix("java")?.parse::<u32>().ok())
        .max()
}

/// The Java runtime a server was installed against: `(JAVA_HOME, env)`.
fn java_runtime(tools: &Path, server: &'static str, default: Option<u32>) -> Result<(PathBuf, Vec<(String, String)>), ToolsError> {
    let version = manifest_java(tools, server).or(default).or_else(|| highest_runtime(tools));
    let home = version.map(|n| tools.join("runtimes").join(format!("java{n}")));
    let Some(home) = home.filter(|h| is_file(&h.join("bin/java"))) else {
        return Err(ToolsError::Incomplete { server, what: "Java runtime" });
    };
    let mut path = OsString::from(home.join("bin"));
    if let Some(old) = std::env::var_os("PATH") {
        path.push(":");
        path.push(old);
    }
    let env = vec![("JAVA_HOME".to_string(), home.to_string_lossy().into_owned()), ("PATH".to_string(), path.to_string_lossy().into_owned())];
    Ok((home, env))
}

/// FNV-1a, to name a project's Eclipse workspace the same way every run.
fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

fn s(p: PathBuf) -> String {
    p.to_string_lossy().into_owned()
}

fn plain(command: PathBuf, args: &[&str]) -> ServerTemplate {
    ServerTemplate { command: s(command), args: args.iter().map(|a| (*a).to_string()).collect(), env: Vec::new() }
}

/// [`server_for_language`] with every location passed in (for tests): the
/// tools folder, this editor's state folder, and the `node` executable.
pub fn resolve_in(tools: &Path, state: &Path, node: Option<&Path>, language_id: &str, root: &Path) -> Result<ServerTemplate, ToolsError> {
    let server = server_id(language_id).ok_or_else(|| ToolsError::NoServerFor(language_id.to_string()))?;
    let dir = tools.join("servers").join(server);
    let installed = |rel: &str| -> Result<PathBuf, ToolsError> {
        let p = dir.join(rel);
        if is_file(&p) { Ok(p) } else { Err(ToolsError::NotInstalled { server }) }
    };
    let npm = |bin: &str, args: &[&str]| -> Result<ServerTemplate, ToolsError> {
        let script = installed(&format!("node_modules/.bin/{bin}"))?;
        let node = node.ok_or(ToolsError::NeedsNode { server })?;
        let mut a = vec![s(script)];
        a.extend(args.iter().map(|x| (*x).to_string()));
        Ok(ServerTemplate { command: s(node.to_path_buf()), args: a, env: Vec::new() })
    };
    match server {
        "rust" => Ok(plain(installed("rust-analyzer")?, &[])),
        "go" => Ok(plain(installed("gopls")?, &[])),
        "csharp" => Ok(plain(installed("csharp-ls")?, &[])),
        "terraform" => Ok(plain(installed("terraform-ls")?, &["serve"])),
        "dart" => Ok(plain(installed("dart-sdk/bin/dart")?, &["language-server", "--protocol=lsp", "--client-id=kodemill-editor-rust"])),
        "python" => npm("pyright-langserver", &["--stdio"]),
        "typescript" => npm("typescript-language-server", &["--stdio"]),
        "json" => npm("vscode-json-language-server", &["--stdio"]),
        "shell" => npm("bash-language-server", &["start"]),
        "yaml" => npm("yaml-language-server", &["--stdio"]),
        "dockerfile" => npm("docker-langserver", &["--stdio"]),
        "kotlin" => {
            let command = installed("server/bin/kotlin-language-server")?;
            let (_, env) = java_runtime(tools, server, Some(21))?;
            Ok(ServerTemplate { command: s(command), args: Vec::new(), env })
        }
        "java" => {
            installed("bin/jdtls")?;
            let (home, env) = java_runtime(tools, server, None)?;
            let launcher = std::fs::read_dir(dir.join("plugins"))
                .ok()
                .and_then(|rd| rd.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| n.starts_with("org.eclipse.equinox.launcher_") && n.ends_with(".jar")).min())
                .ok_or(ToolsError::Incomplete { server, what: "launcher jar" })?;
            let arch = if cfg!(target_arch = "aarch64") { "_arm" } else { "" };
            let config = if cfg!(target_os = "macos") { format!("config_mac{arch}") } else { format!("config_linux{arch}") };
            let workspace = state.join("jdtls").join(format!("{:016x}", fnv(&root.to_string_lossy())));
            let args = [
                "-Declipse.application=org.eclipse.jdt.ls.core.id1",
                "-Dosgi.bundles.defaultStartLevel=4",
                "-Declipse.product=org.eclipse.jdt.ls.core.product",
                "-Xmx1G",
                "--add-modules=ALL-SYSTEM",
                "--add-opens",
                "java.base/java.util=ALL-UNNAMED",
                "--add-opens",
                "java.base/java.lang=ALL-UNNAMED",
                "-jar",
            ];
            let mut a: Vec<String> = args.iter().map(|x| (*x).to_string()).collect();
            a.extend([s(dir.join("plugins").join(launcher)), "-configuration".into(), s(dir.join(config)), "-data".into(), s(workspace)]);
            Ok(ServerTemplate { command: s(home.join("bin/java")), args: a, env })
        }
        _ => Err(ToolsError::NoServerFor(language_id.to_string())),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn fake_tools(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("editor-lsp-tools-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(tools: &Path, rel: &str) {
        let p = tools.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "x").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn go(tools: &Path, lang: &str) -> Result<ServerTemplate, ToolsError> {
        resolve_in(tools, &tools.join("state"), Some(Path::new("/usr/bin/node")), lang, Path::new("/proj"))
    }

    #[test]
    fn the_folder_is_fixed_under_home() {
        let t = tools_dir().expect("HOME is set");
        assert!(t.ends_with(".local/share/kodemill-editor/tools"), "{t:?}");
    }

    #[test]
    fn native_servers_run_straight_from_the_folder() {
        let t = fake_tools("native");
        put(&t, "servers/rust/rust-analyzer");
        put(&t, "servers/go/gopls");
        put(&t, "servers/terraform/terraform-ls");
        put(&t, "servers/csharp/csharp-ls");
        put(&t, "servers/dart/dart-sdk/bin/dart");
        let rust = go(&t, "rust").unwrap();
        assert_eq!((rust.command.as_str(), rust.args.len()), (t.join("servers/rust/rust-analyzer").to_str().unwrap(), 0));
        assert_eq!(go(&t, "go").unwrap().command, t.join("servers/go/gopls").to_str().unwrap());
        assert_eq!(go(&t, "terraform").unwrap().args, ["serve"]);
        assert!(go(&t, "csharp").unwrap().command.ends_with("csharp-ls"));
        let dart = go(&t, "dart").unwrap();
        assert_eq!(dart.args[..2], ["language-server", "--protocol=lsp"]);
    }

    #[test]
    fn npm_servers_run_their_script_with_node() {
        let t = fake_tools("npm");
        for (dir, bin) in [("python", "pyright-langserver"), ("shell", "bash-language-server"), ("yaml", "yaml-language-server"), ("dockerfile", "docker-langserver")] {
            put(&t, &format!("servers/{dir}/node_modules/.bin/{bin}"));
        }
        let py = go(&t, "python").unwrap();
        assert_eq!(py.command, "/usr/bin/node");
        assert!(py.args[0].ends_with("servers/python/node_modules/.bin/pyright-langserver"), "{:?}", py.args);
        assert_eq!(py.args[1..], ["--stdio"]);
        assert_eq!(go(&t, "shellscript").unwrap().args[1..], ["start"]);
        assert_eq!(go(&t, "yaml").unwrap().args[1..], ["--stdio"]);
        assert_eq!(go(&t, "dockerfile").unwrap().args[1..], ["--stdio"]);
    }

    #[test]
    fn javascript_typescript_and_json_servers_resolve_once_installed_in_the_folder() {
        let t = fake_tools("tsjson");
        // not installed yet: reported, not guessed, and PATH is not consulted
        assert_eq!(go(&t, "typescript").unwrap_err(), ToolsError::NotInstalled { server: "typescript" });
        assert_eq!(go(&t, "json").unwrap_err(), ToolsError::NotInstalled { server: "json" });
        put(&t, "servers/typescript/node_modules/.bin/typescript-language-server");
        put(&t, "servers/json/node_modules/.bin/vscode-json-language-server");
        for lang in ["typescript", "javascript", "typescriptreact", "javascriptreact"] {
            let s = go(&t, lang).unwrap();
            assert_eq!(s.command, "/usr/bin/node");
            assert!(s.args[0].ends_with("servers/typescript/node_modules/.bin/typescript-language-server"), "{lang}: {:?}", s.args);
            assert_eq!(s.args[1..], ["--stdio"]);
        }
        for lang in ["json", "jsonc"] {
            let s = go(&t, lang).unwrap();
            assert!(s.args[0].ends_with("servers/json/node_modules/.bin/vscode-json-language-server"), "{lang}: {:?}", s.args);
        }
    }

    #[test]
    fn without_node_the_npm_servers_say_so() {
        let t = fake_tools("nonode");
        put(&t, "servers/python/node_modules/.bin/pyright-langserver");
        let e = resolve_in(&t, &t, None, "python", Path::new("/p")).unwrap_err();
        assert_eq!(e, ToolsError::NeedsNode { server: "python" });
        assert_eq!(e.to_string(), "python server needs node on PATH");
    }

    #[test]
    fn missing_servers_and_unknown_languages_are_reported_not_guessed() {
        let t = fake_tools("missing");
        assert_eq!(go(&t, "rust").unwrap_err(), ToolsError::NotInstalled { server: "rust" });
        assert_eq!(go(&t, "cobol").unwrap_err(), ToolsError::NoServerFor("cobol".into()));
        assert_eq!(go(&t, "c").unwrap_err().to_string(), "no server for c in the tools folder");
    }

    #[test]
    fn a_server_on_path_is_never_used() {
        // the resolver takes no PATH input: an empty folder means "not installed"
        let t = fake_tools("nopath");
        assert!(matches!(go(&t, "go"), Err(ToolsError::NotInstalled { .. })));
    }

    #[test]
    fn kotlin_uses_the_java_runtime_from_the_folder() {
        let t = fake_tools("kotlin");
        put(&t, "servers/kotlin/server/bin/kotlin-language-server");
        assert_eq!(go(&t, "kotlin").unwrap_err(), ToolsError::Incomplete { server: "kotlin", what: "Java runtime" });
        put(&t, "runtimes/java21/bin/java");
        let k = go(&t, "kotlin").unwrap();
        let home = t.join("runtimes/java21");
        assert!(k.env.contains(&("JAVA_HOME".into(), home.to_str().unwrap().into())));
        let path = &k.env.iter().find(|(n, _)| n == "PATH").unwrap().1;
        assert!(path.starts_with(home.join("bin").to_str().unwrap()), "{path}");
    }

    #[test]
    fn jdtls_runs_on_the_manifest_runtime_with_a_per_project_workspace_of_its_own() {
        let t = fake_tools("java");
        put(&t, "servers/java/bin/jdtls");
        put(&t, "servers/java/plugins/org.eclipse.equinox.launcher_1.7.0.jar");
        put(&t, "runtimes/java21/bin/java");
        put(&t, "runtimes/java25/bin/java");
        std::fs::write(t.join("manifest.json"), r#"{"servers":{"java":{"version":"1","extra":{"java":"25"}}}}"#).unwrap();
        let a = resolve_in(&t, &t.join("state"), None, "java", Path::new("/proj/a")).unwrap();
        assert_eq!(a.command, t.join("runtimes/java25/bin/java").to_str().unwrap());
        let jar = a.args.iter().position(|x| x == "-jar").unwrap();
        assert!(a.args[jar + 1].ends_with("org.eclipse.equinox.launcher_1.7.0.jar"));
        let data = &a.args[a.args.iter().position(|x| x == "-data").unwrap() + 1];
        assert!(data.starts_with(t.join("state/jdtls").to_str().unwrap()), "own state, not the Electron app's workspaces: {data}");
        assert!(!data.contains("kodemill-editor/tools/workspaces"));
        let b = resolve_in(&t, &t.join("state"), None, "java", Path::new("/proj/b")).unwrap();
        let data_b = &b.args[b.args.iter().position(|x| x == "-data").unwrap() + 1];
        assert_ne!(data, data_b, "one workspace per project");
        // no manifest entry: the newest runtime in the folder
        std::fs::remove_file(t.join("manifest.json")).unwrap();
        let c = resolve_in(&t, &t.join("state"), None, "java", Path::new("/proj/a")).unwrap();
        assert!(c.command.contains("java25"));
    }
}
