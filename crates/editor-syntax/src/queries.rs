//! Grammars, highlight queries and the capture-name -> [`TokenKind`] tables.
//! Queries are compiled once per language and shared by every highlighter.

use crate::lang::Lang;
use crate::token::TokenKind;
use std::sync::OnceLock;
use tree_sitter::{Language, Query};

pub(crate) struct LangQuery {
    pub language: Language,
    pub query: Query,
    /// Per capture index: the kind to paint, or `None` for captures that carry
    /// no colour (`@embedded`, `@spell`, `@local.*`, `@_private`, ...).
    pub kinds: Vec<Option<TokenKind>>,
}

static CACHE: [OnceLock<Option<LangQuery>>; Lang::ALL.len()] =
    [const { OnceLock::new() }; Lang::ALL.len()];

/// The compiled grammar and query of `lang`, or `None` if its query failed to
/// compile (then the language is treated as plain text).
pub(crate) fn get(lang: Lang) -> Option<&'static LangQuery> {
    CACHE[lang.index()].get_or_init(|| build(lang)).as_ref()
}

fn grammar_and_source(lang: Lang) -> (Language, String) {
    match lang {
        Lang::Rust => (tree_sitter_rust::LANGUAGE.into(), tree_sitter_rust::HIGHLIGHTS_QUERY.into()),
        Lang::Json => (tree_sitter_json::LANGUAGE.into(), tree_sitter_json::HIGHLIGHTS_QUERY.into()),
        Lang::JavaScript => (
            tree_sitter_javascript::LANGUAGE.into(),
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
            ),
        ),
        // The TypeScript query only adds to the JavaScript one, so it goes last
        // (later patterns win).
        Lang::TypeScript => (
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            format!(
                "{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            ),
        ),
        Lang::Tsx => (
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            format!(
                "{}\n{}\n{}",
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
                tree_sitter_typescript::HIGHLIGHTS_QUERY
            ),
        ),
        Lang::Python => {
            (tree_sitter_python::LANGUAGE.into(), tree_sitter_python::HIGHLIGHTS_QUERY.into())
        }
        Lang::Toml => {
            (tree_sitter_toml_ng::LANGUAGE.into(), tree_sitter_toml_ng::HIGHLIGHTS_QUERY.into())
        }
        Lang::Css => (tree_sitter_css::LANGUAGE.into(), tree_sitter_css::HIGHLIGHTS_QUERY.into()),
        Lang::Html => (tree_sitter_html::LANGUAGE.into(), tree_sitter_html::HIGHLIGHTS_QUERY.into()),
        Lang::Bash => (tree_sitter_bash::LANGUAGE.into(), tree_sitter_bash::HIGHLIGHT_QUERY.into()),
        Lang::Go => (tree_sitter_go::LANGUAGE.into(), tree_sitter_go::HIGHLIGHTS_QUERY.into()),
        Lang::C => (tree_sitter_c::LANGUAGE.into(), tree_sitter_c::HIGHLIGHT_QUERY.into()),
        Lang::Yaml => (tree_sitter_yaml::LANGUAGE.into(), tree_sitter_yaml::HIGHLIGHTS_QUERY.into()),
        Lang::Dockerfile => (tree_sitter_containerfile::LANGUAGE.into(), tree_sitter_containerfile::HIGHLIGHTS_QUERY.into()),
        Lang::Java => (tree_sitter_java::LANGUAGE.into(), tree_sitter_java::HIGHLIGHTS_QUERY.into()),
        Lang::CSharp => (tree_sitter_c_sharp::LANGUAGE.into(), tree_sitter_c_sharp::HIGHLIGHTS_QUERY.into()),
        Lang::Dart => (tree_sitter_dart::LANGUAGE.into(), tree_sitter_dart::HIGHLIGHTS_QUERY.into()),
        // these two grammar crates ship no highlight query; ours are in queries/
        Lang::Kotlin => (tree_sitter_kotlin_ng::LANGUAGE.into(), include_str!("../queries/kotlin.scm").into()),
        Lang::Terraform => (tree_sitter_hcl::LANGUAGE.into(), include_str!("../queries/hcl.scm").into()),
    }
}

fn build(lang: Lang) -> Option<LangQuery> {
    let (language, source) = grammar_and_source(lang);
    let query = Query::new(&language, &source).ok()?;
    let kinds = query
        .capture_names()
        .iter()
        .map(|name| {
            let skip = name.starts_with('_')
                || matches!(*name, "embedded" | "spell" | "nospell" | "conceal")
                || name.starts_with("local.")
                || name.starts_with("injection.");
            (!skip).then(|| TokenKind::from_capture(name))
        })
        .collect();
    Some(LangQuery { language, query, kinds })
}
