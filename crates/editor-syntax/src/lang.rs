//! Supported languages and the small per-language editing hints.

use std::path::Path;

/// A language with a tree-sitter grammar and highlight query.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Rust,
    Json,
    JavaScript,
    TypeScript,
    /// TypeScript with JSX.
    Tsx,
    Python,
    Toml,
    Css,
    Html,
    Bash,
    Go,
    C,
    Yaml,
    /// Dockerfile and Containerfile.
    Dockerfile,
    Java,
    Kotlin,
    CSharp,
    /// Terraform and other HCL.
    Terraform,
    Dart,
}

/// Comment delimiters of a language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommentTokens {
    /// Prefix of a line comment, e.g. `//`.
    pub line: Option<&'static str>,
    /// Opening and closing delimiter of a block comment, e.g. `("/*", "*/")`.
    pub block: Option<(&'static str, &'static str)>,
}

const BRACKETS: &[(char, char)] = &[('{', '}'), ('[', ']'), ('(', ')')];
const BRACKETS_JSON: &[(char, char)] = &[('{', '}'), ('[', ']')];
const BRACKETS_HTML: &[(char, char)] = &[('<', '>')];

const CLOSE_C_LIKE: &[(char, char)] =
    &[('{', '}'), ('[', ']'), ('(', ')'), ('"', '"'), ('\'', '\'')];
// Rust: a lone `'` is usually a lifetime, so it is not auto-closed.
const CLOSE_RUST: &[(char, char)] = &[('{', '}'), ('[', ']'), ('(', ')'), ('"', '"')];
const CLOSE_JS: &[(char, char)] =
    &[('{', '}'), ('[', ']'), ('(', ')'), ('"', '"'), ('\'', '\''), ('`', '`')];
const CLOSE_JSON: &[(char, char)] = &[('{', '}'), ('[', ']'), ('"', '"')];
const CLOSE_HTML: &[(char, char)] = &[('"', '"'), ('\'', '\''), ('(', ')'), ('[', ']'), ('{', '}')];
const CLOSE_BASH: &[(char, char)] =
    &[('{', '}'), ('[', ']'), ('(', ')'), ('"', '"'), ('\'', '\''), ('`', '`')];
const CLOSE_GO: &[(char, char)] = CLOSE_BASH;

const INDENT_BRACES: &[char] = &['{', '(', '['];
const INDENT_PYTHON: &[char] = &[':', '(', '[', '{'];
const INDENT_JSON: &[char] = &['{', '['];
const INDENT_CSS: &[char] = &['{', '('];
const INDENT_NONE: &[char] = &[];
const INDENT_YAML: &[char] = &[':'];

impl Lang {
    /// Every language this crate can highlight.
    pub const ALL: [Lang; 19] = [
        Lang::Rust,
        Lang::Json,
        Lang::JavaScript,
        Lang::TypeScript,
        Lang::Tsx,
        Lang::Python,
        Lang::Toml,
        Lang::Css,
        Lang::Html,
        Lang::Bash,
        Lang::Go,
        Lang::C,
        Lang::Yaml,
        Lang::Dockerfile,
        Lang::Java,
        Lang::Kotlin,
        Lang::CSharp,
        Lang::Terraform,
        Lang::Dart,
    ];

    pub(crate) fn index(self) -> usize {
        Lang::ALL.iter().position(|l| *l == self).unwrap_or(0)
    }

    /// Language for a file path, from the file name or its (case-insensitive)
    /// extension. `None` for anything unknown.
    pub fn from_path(path: &Path) -> Option<Lang> {
        let name = path.file_name()?.to_str()?;
        match name {
            "Cargo.lock" | "Pipfile" | "poetry.lock" => return Some(Lang::Toml),
            ".bashrc" | ".bash_profile" | ".bash_login" | ".bash_logout" | ".profile"
            | ".zshrc" | ".zshenv" | ".zprofile" | "PKGBUILD" => return Some(Lang::Bash),
            "Dockerfile" | "Containerfile" => return Some(Lang::Dockerfile),
            _ if name.starts_with("Dockerfile.") || name.starts_with("Containerfile.") => {
                return Some(Lang::Dockerfile);
            }
            _ => {}
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Lang::Rust,
            "json" | "jsonc" | "json5" | "geojson" | "webmanifest" | "map" => Lang::Json,
            "js" | "jsx" | "mjs" | "cjs" => Lang::JavaScript,
            "ts" | "mts" | "cts" => Lang::TypeScript,
            "tsx" => Lang::Tsx,
            "py" | "pyi" | "pyw" | "pyx" => Lang::Python,
            "toml" => Lang::Toml,
            "css" => Lang::Css,
            "html" | "htm" | "xhtml" => Lang::Html,
            "sh" | "bash" | "zsh" | "ksh" => Lang::Bash,
            "go" => Lang::Go,
            "c" | "h" => Lang::C,
            "yaml" | "yml" => Lang::Yaml,
            "dockerfile" | "containerfile" => Lang::Dockerfile,
            "java" => Lang::Java,
            "kt" | "kts" => Lang::Kotlin,
            "cs" => Lang::CSharp,
            "tf" | "tfvars" | "hcl" => Lang::Terraform,
            "dart" => Lang::Dart,
            _ => return None,
        })
    }

    /// Language for a language id or common alias (case-insensitive), such as
    /// the ids used by LSP (`"typescriptreact"`, `"shellscript"`) or short names
    /// (`"py"`, `"rs"`, `"js"`).
    pub fn from_name(name: &str) -> Option<Lang> {
        Some(match name.trim().to_ascii_lowercase().as_str() {
            "rust" | "rs" => Lang::Rust,
            "json" | "jsonc" | "json5" => Lang::Json,
            "javascript" | "js" | "jsx" | "javascriptreact" | "mjs" | "cjs" | "node" => {
                Lang::JavaScript
            }
            "typescript" | "ts" => Lang::TypeScript,
            "tsx" | "typescriptreact" => Lang::Tsx,
            "python" | "py" | "python3" | "py3" => Lang::Python,
            "toml" => Lang::Toml,
            "css" => Lang::Css,
            "html" | "htm" | "xhtml" => Lang::Html,
            "bash" | "sh" | "shell" | "shellscript" | "zsh" | "ksh" => Lang::Bash,
            "go" | "golang" => Lang::Go,
            "c" | "h" => Lang::C,
            "yaml" | "yml" => Lang::Yaml,
            "dockerfile" | "containerfile" => Lang::Dockerfile,
            "java" => Lang::Java,
            "kotlin" | "kt" | "kts" => Lang::Kotlin,
            "csharp" | "c#" | "cs" => Lang::CSharp,
            "terraform" | "tf" | "hcl" | "terraform-vars" => Lang::Terraform,
            "dart" => Lang::Dart,
            _ => return None,
        })
    }

    /// LSP-style language identifier (`textDocument.languageId`).
    pub fn id(self) -> &'static str {
        match self {
            Lang::Rust => "rust",
            Lang::Json => "json",
            Lang::JavaScript => "javascript",
            Lang::TypeScript => "typescript",
            Lang::Tsx => "typescriptreact",
            Lang::Python => "python",
            Lang::Toml => "toml",
            Lang::Css => "css",
            Lang::Html => "html",
            Lang::Bash => "shellscript",
            Lang::Go => "go",
            Lang::C => "c",
            Lang::Yaml => "yaml",
            Lang::Dockerfile => "dockerfile",
            Lang::Java => "java",
            Lang::Kotlin => "kotlin",
            Lang::CSharp => "csharp",
            Lang::Terraform => "terraform",
            Lang::Dart => "dart",
        }
    }

    /// Delimiters used to comment code out.
    pub fn comment_tokens(self) -> CommentTokens {
        const SLASH_STAR: Option<(&str, &str)> = Some(("/*", "*/"));
        match self {
            Lang::Rust
            | Lang::JavaScript
            | Lang::TypeScript
            | Lang::Tsx
            | Lang::Go
            | Lang::C
            | Lang::Java
            | Lang::Kotlin
            | Lang::CSharp
            | Lang::Dart => CommentTokens { line: Some("//"), block: SLASH_STAR },
            Lang::Terraform => CommentTokens { line: Some("#"), block: SLASH_STAR },
            Lang::Json => CommentTokens { line: None, block: None },
            Lang::Python | Lang::Toml | Lang::Bash | Lang::Yaml | Lang::Dockerfile => {
                CommentTokens { line: Some("#"), block: None }
            }
            Lang::Css => CommentTokens { line: None, block: SLASH_STAR },
            Lang::Html => CommentTokens { line: None, block: Some(("<!--", "-->")) },
        }
    }

    /// Bracket pairs that are highlighted/matched as pairs, as (open, close).
    /// HTML uses `<` `>` (tag brackets); the others use `{}` `[]` `()`.
    pub fn bracket_pairs(self) -> &'static [(char, char)] {
        match self {
            Lang::Json => BRACKETS_JSON,
            Lang::Html => BRACKETS_HTML,
            _ => BRACKETS,
        }
    }

    /// Pairs to insert together when the user types the opening char, as
    /// (open, close). Quotes have the same char on both sides.
    pub fn auto_close_pairs(self) -> &'static [(char, char)] {
        match self {
            Lang::Rust => CLOSE_RUST,
            Lang::Json | Lang::Toml | Lang::Yaml | Lang::Dockerfile | Lang::Terraform => CLOSE_JSON,
            Lang::JavaScript | Lang::TypeScript | Lang::Tsx => CLOSE_JS,
            Lang::Html => CLOSE_HTML,
            Lang::Bash => CLOSE_BASH,
            Lang::Go => CLOSE_GO,
            Lang::Python | Lang::Css | Lang::C | Lang::Java | Lang::Kotlin | Lang::CSharp | Lang::Dart => CLOSE_C_LIKE,
        }
    }

    /// Heuristic: if a line (ignoring trailing whitespace) ends with one of
    /// these chars, the next line should be indented one level deeper.
    pub fn indent_after(self) -> &'static [char] {
        match self {
            Lang::Python => INDENT_PYTHON,
            Lang::Json | Lang::Toml => INDENT_JSON,
            Lang::Css => INDENT_CSS,
            Lang::Html | Lang::Dockerfile => INDENT_NONE,
            Lang::Yaml => INDENT_YAML,
            _ => INDENT_BRACES,
        }
    }
}
