//! The languages added for the servers in the tools folder: YAML, Dockerfile,
//! Java, Kotlin, C#, Terraform and Dart. Each must have a grammar whose
//! query compiles (a query that fails turns the language into plain text
//! without any error) and colour the usual things.

use editor_core::Buffer;
use editor_syntax::{Highlighter, Lang, TokenKind};
use std::path::Path;
use TokenKind::String as Text;
use TokenKind::{Attribute, Comment, Constant, Function, Keyword, Namespace, Number, Parameter, Property, Punctuation, Type};

/// `(word, kind)` pairs found on the given text, as the word at each span.
fn painted(lang: Lang, text: &str) -> Vec<(String, TokenKind)> {
    let buf = Buffer::new(text);
    let mut h = Highlighter::new(lang);
    h.reparse(&buf, &[]);
    let spans = h.spans_for_lines(&buf, 0, buf.len_lines());
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        for s in &spans[i] {
            out.push((chars[s.start_col..s.end_col].iter().collect(), s.kind));
        }
    }
    out
}

#[track_caller]
fn expect(lang: Lang, text: &str, want: &[(&str, TokenKind)]) {
    let got = painted(lang, text);
    assert!(!got.is_empty(), "{lang:?}: nothing was coloured (did the query fail to compile?)");
    for (word, kind) in want {
        assert!(got.iter().any(|(w, k)| w == word && k == kind), "{lang:?}: expected {word:?} as {kind:?}; got {got:?}");
    }
}

#[test]
fn yaml_colours_keys_scalars_and_comments() {
    expect(Lang::Yaml, "# note\nname: demo\nitems:\n  - \"two\"\nenabled: true\ncount: 3\n", &[("# note", Comment), ("name", Property), ("demo", Text), ("\"two\"", Text), ("true", Constant), ("3", Number)]);
}

#[test]
fn dockerfile_colours_instructions_strings_and_comments() {
    expect(Lang::Dockerfile, "# base\nFROM rust:1.80 AS build\nRUN cargo build\nENV A=\"b\"\n", &[("# base", Comment), ("FROM", Keyword), ("AS", Keyword), ("RUN", Keyword), ("ENV", Keyword), ("\"b\"", Text)]);
}

#[test]
fn java_colours_keywords_types_methods_strings_numbers() {
    expect(Lang::Java, "// c\npublic class Main {\n    private int n = 3;\n    void run() { System.out.println(\"hi\"); }\n}\n", &[("// c", Comment), ("public", Keyword), ("class", Keyword), ("Main", Type), ("int", Type), ("3", Number), ("println", Function), ("\"hi\"", Text)]);
}

#[test]
fn kotlin_colours_keywords_types_functions_strings_and_builtins() {
    expect(
        Lang::Kotlin,
        "// c\npackage demo\n@Test\nclass Main(val name: String) {\n    fun greet(n: Int): String {\n        val s = \"hi $name\"\n        return if (n > 1) s else null.toString()\n    }\n}\n",
        &[("// c", Comment), ("package", Keyword), ("demo", Namespace), ("class", Keyword), ("Main", Type), ("fun", Keyword), ("greet", Function), ("n", Parameter), ("Int", Type), ("\"hi $name\"", Text), ("1", Number), ("null", Constant), ("toString", Function), ("@Test", Attribute)],
    );
}

#[test]
fn csharp_colours_keywords_types_methods_strings() {
    expect(Lang::CSharp, "// c\nusing System;\npublic class Main {\n    private int n = 3;\n    public static void Run(string[] a) { Console.WriteLine(\"hi\"); }\n}\n", &[("// c", Comment), ("using", Keyword), ("public", Keyword), ("class", Keyword), ("Main", Type), ("3", Number), ("Run", Function), ("WriteLine", Function), ("\"hi\"", Text)]);
}

#[test]
fn terraform_colours_block_types_attributes_strings_and_interpolation() {
    expect(
        Lang::Terraform,
        "# c\nresource \"aws_instance\" \"web\" {\n  ami   = var.ami\n  count = 3\n  on    = true\n  name  = \"x-${var.name}\"\n}\n",
        &[("# c", Comment), ("resource", Keyword), ("\"aws_instance\"", Text), ("ami", Property), ("3", Number), ("true", Constant), ("${", Punctuation)],
    );
}

#[test]
fn dart_colours_keywords_types_functions_strings() {
    expect(Lang::Dart, "// c\nimport 'dart:io';\nclass Main {\n  final int n = 3;\n  void run(String name) { print('hi'); }\n}\n", &[("// c", Comment), ("import", Keyword), ("'dart:io'", Text), ("class", Keyword), ("Main", Type), ("3", Number), ("run", Function), ("name", Parameter), ("print", Function)]);
}

#[test]
fn every_language_has_a_working_grammar() {
    // spans for a comment prove the query compiled; one per language
    let comments: [(Lang, &str); 19] = [
        (Lang::Rust, "// x"),
        (Lang::Json, "{}"),
        (Lang::JavaScript, "// x"),
        (Lang::TypeScript, "// x"),
        (Lang::Tsx, "// x"),
        (Lang::Python, "# x"),
        (Lang::Toml, "# x"),
        (Lang::Css, "/* x */"),
        (Lang::Html, "<!-- x -->"),
        (Lang::Bash, "# x"),
        (Lang::Go, "// x"),
        (Lang::C, "// x"),
        (Lang::Yaml, "# x"),
        (Lang::Dockerfile, "# x"),
        (Lang::Java, "// x"),
        (Lang::Kotlin, "// x"),
        (Lang::CSharp, "// x"),
        (Lang::Terraform, "# x"),
        (Lang::Dart, "// x"),
    ];
    assert_eq!(Lang::ALL.len(), comments.len());
    for (lang, text) in comments {
        if lang == Lang::Json {
            // JSON has no comments in its grammar; check a string instead
            assert!(!painted(lang, "{\"a\": 1}").is_empty(), "{lang:?}");
            continue;
        }
        assert!(painted(lang, text).iter().any(|(_, k)| *k == Comment), "{lang:?}: comment not coloured");
    }
}

#[test]
fn files_and_names_are_recognised() {
    let p = |s: &str| Lang::from_path(Path::new(s));
    assert_eq!(p("a/config.yml"), Some(Lang::Yaml));
    assert_eq!(p("ci.YAML"), Some(Lang::Yaml));
    assert_eq!(p("Dockerfile"), Some(Lang::Dockerfile));
    assert_eq!(p("Dockerfile.dev"), Some(Lang::Dockerfile));
    assert_eq!(p("Containerfile"), Some(Lang::Dockerfile));
    assert_eq!(p("app.dockerfile"), Some(Lang::Dockerfile));
    assert_eq!(p("Main.java"), Some(Lang::Java));
    assert_eq!(p("build.gradle.kts"), Some(Lang::Kotlin));
    assert_eq!(p("App.kt"), Some(Lang::Kotlin));
    assert_eq!(p("Program.cs"), Some(Lang::CSharp));
    assert_eq!(p("main.tf"), Some(Lang::Terraform));
    assert_eq!(p("prod.tfvars"), Some(Lang::Terraform));
    assert_eq!(p("main.dart"), Some(Lang::Dart));
    assert_eq!(p("notes.txt"), None);
    for l in Lang::ALL {
        assert_eq!(Lang::from_name(l.id()), Some(l), "{l:?}: its LSP id must name it back");
    }
    assert_eq!(Lang::from_name("c#"), Some(Lang::CSharp));
    assert_eq!(Lang::from_name("tf"), Some(Lang::Terraform));
}

#[test]
fn comment_markers_and_editing_hints_fit_each_language() {
    for l in [Lang::Java, Lang::Kotlin, Lang::CSharp, Lang::Dart] {
        let c = l.comment_tokens();
        assert_eq!((c.line, c.block), (Some("//"), Some(("/*", "*/"))), "{l:?}");
    }
    for l in [Lang::Yaml, Lang::Dockerfile] {
        assert_eq!(l.comment_tokens().line, Some("#"));
    }
    assert_eq!(Lang::Terraform.comment_tokens().line, Some("#"));
    assert_eq!(Lang::Terraform.comment_tokens().block, Some(("/*", "*/")));
    assert_eq!(Lang::Yaml.indent_after(), &[':']);
    assert!(Lang::Java.indent_after().contains(&'{'));
}
