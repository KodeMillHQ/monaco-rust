//! Conversion of raw LSP JSON results into the plain editor types.
//!
//! `lsp-types` is used only here, to deserialize server payloads; none of its
//! types appear in the public API. Parsing is element-wise tolerant: one
//! malformed completion item or diagnostic does not discard the rest.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::text::{DocText, uri_to_path, utf16_to_char_col};
use crate::types::{
    CompletionItem, CompletionKind, Diagnostic, Location, Severity, SignatureHelp, SignatureInfo,
    TextRange,
};

/// Looks up the text of an open document by URI.
pub(crate) type DocLookup<'a> = &'a dyn Fn(&str) -> Option<Arc<DocText>>;

fn convert_range(doc: Option<&DocText>, r: &lsp_types::Range) -> TextRange {
    let s = (r.start.line as usize, r.start.character as usize);
    let e = (r.end.line as usize, r.end.character as usize);
    match doc {
        Some(d) => TextRange {
            start: d.utf16_to_char(s),
            end: d.utf16_to_char(e),
        },
        None => TextRange { start: s, end: e },
    }
}

fn documentation_to_string(d: &lsp_types::Documentation) -> String {
    match d {
        lsp_types::Documentation::String(s) => s.clone(),
        lsp_types::Documentation::MarkupContent(m) => m.value.clone(),
    }
}

/// Parses `textDocument/publishDiagnostics` params.
pub(crate) fn parse_diagnostics(
    params: &Value,
    lookup: DocLookup<'_>,
) -> Option<(String, Option<i32>, Vec<Diagnostic>)> {
    let uri = params.get("uri")?.as_str()?.to_owned();
    let version = params
        .get("version")
        .and_then(Value::as_i64)
        .and_then(|v| i32::try_from(v).ok());
    let doc = lookup(&uri);
    let items = params
        .get("diagnostics")
        .and_then(Value::as_array)
        .map(|a| a.as_slice())
        .unwrap_or(&[]);
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        let Ok(d) = serde_json::from_value::<lsp_types::Diagnostic>(v.clone()) else {
            continue;
        };
        let severity = match d.severity {
            Some(lsp_types::DiagnosticSeverity::WARNING) => Severity::Warning,
            Some(lsp_types::DiagnosticSeverity::INFORMATION) => Severity::Info,
            Some(lsp_types::DiagnosticSeverity::HINT) => Severity::Hint,
            _ => Severity::Error,
        };
        let code = d.code.map(|c| match c {
            lsp_types::NumberOrString::Number(n) => n.to_string(),
            lsp_types::NumberOrString::String(s) => s,
        });
        out.push(Diagnostic {
            range: convert_range(doc.as_deref(), &d.range),
            severity,
            message: d.message,
            source: d.source,
            code,
        });
    }
    Some((uri, version, out))
}

fn map_kind(k: Option<lsp_types::CompletionItemKind>) -> CompletionKind {
    use lsp_types::CompletionItemKind as K;
    match k {
        Some(K::TEXT) => CompletionKind::Text,
        Some(K::METHOD) => CompletionKind::Method,
        Some(K::FUNCTION) => CompletionKind::Function,
        Some(K::CONSTRUCTOR) => CompletionKind::Constructor,
        Some(K::FIELD) => CompletionKind::Field,
        Some(K::VARIABLE) => CompletionKind::Variable,
        Some(K::CLASS) => CompletionKind::Class,
        Some(K::INTERFACE) => CompletionKind::Interface,
        Some(K::MODULE) => CompletionKind::Module,
        Some(K::PROPERTY) => CompletionKind::Property,
        Some(K::UNIT) => CompletionKind::Unit,
        Some(K::VALUE) => CompletionKind::Value,
        Some(K::ENUM) => CompletionKind::Enum,
        Some(K::KEYWORD) => CompletionKind::Keyword,
        Some(K::SNIPPET) => CompletionKind::Snippet,
        Some(K::COLOR) => CompletionKind::Color,
        Some(K::FILE) => CompletionKind::File,
        Some(K::REFERENCE) => CompletionKind::Reference,
        Some(K::FOLDER) => CompletionKind::Folder,
        Some(K::ENUM_MEMBER) => CompletionKind::EnumMember,
        Some(K::CONSTANT) => CompletionKind::Constant,
        Some(K::STRUCT) => CompletionKind::Struct,
        Some(K::EVENT) => CompletionKind::Event,
        Some(K::OPERATOR) => CompletionKind::Operator,
        Some(K::TYPE_PARAMETER) => CompletionKind::TypeParameter,
        _ => CompletionKind::Other,
    }
}

/// Parses a `textDocument/completion` result (array, `CompletionList` or
/// null). `isIncomplete` is ignored.
pub(crate) fn parse_completion(
    result: &Value,
    doc: Option<&DocText>,
) -> Result<Vec<CompletionItem>, String> {
    let items: &[Value] = match result {
        Value::Null => &[],
        Value::Array(a) => a,
        Value::Object(o) => match o.get("items") {
            Some(Value::Array(a)) => a,
            _ => return Err("completion result has no `items` array".into()),
        },
        _ => return Err("unexpected completion result shape".into()),
    };
    let mut out = Vec::with_capacity(items.len());
    for v in items {
        let Ok(it) = serde_json::from_value::<lsp_types::CompletionItem>(v.clone()) else {
            continue;
        };
        let text_edit = it.text_edit.map(|te| match te {
            lsp_types::CompletionTextEdit::Edit(e) => (convert_range(doc, &e.range), e.new_text),
            lsp_types::CompletionTextEdit::InsertAndReplace(e) => {
                (convert_range(doc, &e.insert), e.new_text)
            }
        });
        let insert_text = it
            .insert_text
            .or_else(|| text_edit.as_ref().map(|(_, t)| t.clone()))
            .unwrap_or_else(|| it.label.clone());
        out.push(CompletionItem {
            kind: map_kind(it.kind),
            detail: it.detail,
            documentation: it.documentation.as_ref().map(documentation_to_string),
            filter_text: it.filter_text.unwrap_or_else(|| it.label.clone()),
            sort_text: it.sort_text.unwrap_or_else(|| it.label.clone()),
            insert_text,
            text_edit,
            label: it.label,
        });
    }
    Ok(out)
}

fn marked_string(m: &lsp_types::MarkedString) -> String {
    match m {
        lsp_types::MarkedString::String(s) => s.clone(),
        lsp_types::MarkedString::LanguageString(l) => {
            format!("```{}\n{}\n```", l.language, l.value)
        }
    }
}

/// Parses a `textDocument/hover` result into display text. Markdown is kept
/// as markdown source. `None` for a null/empty hover.
pub(crate) fn parse_hover(result: &Value) -> Result<Option<String>, String> {
    if result.is_null() {
        return Ok(None);
    }
    let h: lsp_types::Hover =
        serde_json::from_value(result.clone()).map_err(|e| format!("bad hover result: {e}"))?;
    let text = match h.contents {
        lsp_types::HoverContents::Scalar(m) => marked_string(&m),
        lsp_types::HoverContents::Array(a) => a
            .iter()
            .map(marked_string)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        lsp_types::HoverContents::Markup(m) => m.value,
    };
    Ok(if text.trim().is_empty() { None } else { Some(text) })
}

fn char_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices().nth(char_idx).map_or(s.len(), |(b, _)| b)
}

/// Parses a `textDocument/signatureHelp` result. `None` when null or when
/// the server returned no signatures.
pub(crate) fn parse_signature_help(result: &Value) -> Result<Option<SignatureHelp>, String> {
    if result.is_null() {
        return Ok(None);
    }
    let h: lsp_types::SignatureHelp = serde_json::from_value(result.clone())
        .map_err(|e| format!("bad signatureHelp result: {e}"))?;
    if h.signatures.is_empty() {
        return Ok(None);
    }
    let active_signature = (h.active_signature.unwrap_or(0) as usize).min(h.signatures.len() - 1);
    let active_parameter = h
        .signatures
        .get(active_signature)
        .and_then(|s| s.active_parameter)
        .or(h.active_parameter)
        .unwrap_or(0) as usize;
    let signatures = h
        .signatures
        .iter()
        .map(|s| {
            let mut search_from = 0usize; // byte offset where the next string label may match
            let mut parameters = Vec::new();
            for p in s.parameters.as_deref().unwrap_or(&[]) {
                let span = match &p.label {
                    lsp_types::ParameterLabel::LabelOffsets([a, b]) => {
                        let a = utf16_to_char_col(&s.label, *a as usize);
                        let b = utf16_to_char_col(&s.label, *b as usize).max(a);
                        search_from = char_to_byte(&s.label, b);
                        (a, b)
                    }
                    lsp_types::ParameterLabel::Simple(text) => {
                        let found = if text.is_empty() {
                            None
                        } else {
                            s.label[search_from..]
                                .find(text.as_str())
                                .map(|i| i + search_from)
                                .or_else(|| s.label.find(text.as_str()))
                        };
                        match found {
                            Some(byte) => {
                                let a = s.label[..byte].chars().count();
                                let b = a + text.chars().count();
                                search_from = byte + text.len();
                                (a, b)
                            }
                            None => (0, 0),
                        }
                    }
                };
                parameters.push(span);
            }
            SignatureInfo {
                label: s.label.clone(),
                documentation: s.documentation.as_ref().map(documentation_to_string),
                parameters,
            }
        })
        .collect();
    Ok(Some(SignatureHelp {
        signatures,
        active_signature,
        active_parameter,
    }))
}

/// Parses a `textDocument/definition` result: a `Location`, an array of
/// `Location`s, an array of `LocationLink`s, or null. Targets that are not
/// `file://` URIs are skipped. Columns are converted using the open document
/// text when the file is open, otherwise the file is read from disk; if it
/// cannot be read the columns pass through unconverted.
pub(crate) fn parse_definition(
    result: &Value,
    lookup: DocLookup<'_>,
) -> Result<Vec<Location>, String> {
    let entries: Vec<&Value> = match result {
        Value::Null => vec![],
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![result],
        _ => return Err("unexpected definition result shape".into()),
    };
    let mut raw: Vec<(String, lsp_types::Range)> = Vec::new();
    for v in entries {
        if v.get("targetUri").is_some() {
            if let Ok(l) = serde_json::from_value::<lsp_types::LocationLink>(v.clone()) {
                raw.push((l.target_uri.as_str().to_owned(), l.target_selection_range));
            }
        } else if let Ok(l) = serde_json::from_value::<lsp_types::Location>(v.clone()) {
            raw.push((l.uri.as_str().to_owned(), l.range));
        }
    }
    let mut disk: HashMap<PathBuf, Option<DocText>> = HashMap::new();
    let mut out = Vec::new();
    for (uri, range) in raw {
        let Some(path) = uri_to_path(&uri) else {
            continue;
        };
        let range = if let Some(doc) = lookup(&uri) {
            convert_range(Some(&doc), &range)
        } else {
            let doc = disk
                .entry(path.clone())
                .or_insert_with(|| std::fs::read_to_string(&path).ok().map(|t| DocText::new(&t)));
            convert_range(doc.as_ref(), &range)
        };
        out.push(Location { path, range });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn no_docs(_: &str) -> Option<Arc<DocText>> {
        None
    }

    #[test]
    fn diagnostics_convert_astral_columns() {
        // line: `let s = "😀"; BAD` -> BAD at utf16 14..17, char 13..16
        let doc = Arc::new(DocText::new("let s = \"😀\"; BAD\n"));
        let lookup = move |_: &str| Some(doc.clone());
        let p = json!({"uri":"file:///x.rs","version":3,"diagnostics":[
            {"range":{"start":{"line":0,"character":14},"end":{"line":0,"character":17}},
             "severity":2,"message":"bad","source":"mock","code":7}]});
        let (uri, ver, ds) = parse_diagnostics(&p, &lookup).unwrap();
        assert_eq!(uri, "file:///x.rs");
        assert_eq!(ver, Some(3));
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].range, TextRange { start: (0, 13), end: (0, 16) });
        assert_eq!(ds[0].severity, Severity::Warning);
        assert_eq!(ds[0].code.as_deref(), Some("7"));
        assert_eq!(ds[0].source.as_deref(), Some("mock"));
    }

    #[test]
    fn diagnostics_defaults_and_bad_items_skipped() {
        let p = json!({"uri":"file:///x.rs","diagnostics":[
            {"range":{"start":{"line":1,"character":2},"end":{"line":1,"character":4}},"message":"m","code":"E1"},
            {"garbage":true}]});
        let (_, ver, ds) = parse_diagnostics(&p, &no_docs).unwrap();
        assert_eq!(ver, None);
        assert_eq!(ds.len(), 1);
        assert_eq!(ds[0].severity, Severity::Error);
        assert_eq!(ds[0].range.start, (1, 2));
        assert_eq!(ds[0].code.as_deref(), Some("E1"));
    }

    #[test]
    fn diagnostics_severities() {
        let mk = |s: i32| json!({"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"severity":s,"message":"m"});
        let p = json!({"uri":"u","diagnostics":[mk(1),mk(2),mk(3),mk(4)]});
        let (_, _, ds) = parse_diagnostics(&p, &no_docs).unwrap();
        let sev: Vec<_> = ds.iter().map(|d| d.severity).collect();
        assert_eq!(sev, [Severity::Error, Severity::Warning, Severity::Info, Severity::Hint]);
    }

    #[test]
    fn completion_array_and_list_forms() {
        let item = json!({"label":"foo","kind":3});
        let from_array = parse_completion(&json!([item.clone()]), None).unwrap();
        let from_list =
            parse_completion(&json!({"isIncomplete":true,"items":[item]}), None).unwrap();
        assert_eq!(from_array, from_list);
        let it = &from_array[0];
        assert_eq!(it.kind, CompletionKind::Function);
        assert_eq!(it.insert_text, "foo");
        assert_eq!(it.filter_text, "foo");
        assert_eq!(it.sort_text, "foo");
        assert!(it.text_edit.is_none() && it.detail.is_none() && it.documentation.is_none());
        assert!(parse_completion(&Value::Null, None).unwrap().is_empty());
        assert!(parse_completion(&json!("x"), None).is_err());
    }

    #[test]
    fn completion_full_item_with_text_edit() {
        let doc = DocText::new("😀 pri\n");
        let v = json!([{"label":"println","kind":2,"detail":"fn()","sortText":"01","filterText":"print",
            "insertText":"println!","documentation":{"kind":"markdown","value":"**doc**"},
            "textEdit":{"range":{"start":{"line":0,"character":3},"end":{"line":0,"character":6}},"newText":"println"}}]);
        let items = parse_completion(&v, Some(&doc)).unwrap();
        let it = &items[0];
        assert_eq!(it.kind, CompletionKind::Method);
        assert_eq!(it.insert_text, "println!");
        assert_eq!(it.sort_text, "01");
        assert_eq!(it.filter_text, "print");
        assert_eq!(it.documentation.as_deref(), Some("**doc**"));
        assert_eq!(
            it.text_edit,
            Some((TextRange { start: (0, 2), end: (0, 5) }, "println".to_string()))
        );
    }

    #[test]
    fn completion_insert_replace_uses_insert_range_and_text_edit_text() {
        let v = json!([{"label":"x","textEdit":{"newText":"xyz",
            "insert":{"start":{"line":0,"character":1},"end":{"line":0,"character":2}},
            "replace":{"start":{"line":0,"character":1},"end":{"line":0,"character":5}}}}]);
        let it = &parse_completion(&v, None).unwrap()[0];
        assert_eq!(it.insert_text, "xyz");
        assert_eq!(it.text_edit.as_ref().unwrap().0.end, (0, 2));
        assert_eq!(it.kind, CompletionKind::Other);
    }

    #[test]
    fn completion_skips_bad_items_and_unknown_kind() {
        let v = json!([{"label":"a","kind":999},{"nolabel":1},{"label":"b"}]);
        let items = parse_completion(&v, None).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, CompletionKind::Other);
    }

    #[test]
    fn hover_shapes() {
        let md = json!({"contents":{"kind":"markdown","value":"**x**"}});
        assert_eq!(parse_hover(&md).unwrap().as_deref(), Some("**x**"));
        let plain = json!({"contents":"just text"});
        assert_eq!(parse_hover(&plain).unwrap().as_deref(), Some("just text"));
        let arr = json!({"contents":["a",{"language":"rust","value":"fn f()"}]});
        assert_eq!(
            parse_hover(&arr).unwrap().as_deref(),
            Some("a\n\n```rust\nfn f()\n```")
        );
        assert_eq!(parse_hover(&Value::Null).unwrap(), None);
        assert_eq!(parse_hover(&json!({"contents":""})).unwrap(), None);
        assert!(parse_hover(&json!({"nope":1})).is_err());
    }

    #[test]
    fn signature_help_offsets_and_strings() {
        let v = json!({"signatures":[
            {"label":"😀(a: i32, b)","documentation":"docs",
             "parameters":[{"label":[3,9]},{"label":"b"}]}],
            "activeSignature":0,"activeParameter":1});
        let h = parse_signature_help(&v).unwrap().unwrap();
        assert_eq!(h.active_signature, 0);
        assert_eq!(h.active_parameter, 1);
        let s = &h.signatures[0];
        assert_eq!(s.documentation.as_deref(), Some("docs"));
        assert_eq!(s.parameters, vec![(2, 8), (10, 11)]);
    }

    #[test]
    fn signature_help_string_labels_search_forward() {
        let v = json!({"signatures":[{"label":"f(a, a)","parameters":[{"label":"a"},{"label":"a"},{"label":"zzz"}]}]});
        let h = parse_signature_help(&v).unwrap().unwrap();
        assert_eq!(h.signatures[0].parameters, vec![(2, 3), (5, 6), (0, 0)]);
    }

    #[test]
    fn signature_help_active_parameter_per_signature_wins_and_clamps() {
        let v = json!({"signatures":[{"label":"a"},{"label":"b","activeParameter":2}],
                       "activeSignature":9,"activeParameter":0});
        let h = parse_signature_help(&v).unwrap().unwrap();
        assert_eq!(h.active_signature, 1);
        assert_eq!(h.active_parameter, 2);
    }

    #[test]
    fn signature_help_null_and_empty() {
        assert_eq!(parse_signature_help(&Value::Null).unwrap(), None);
        assert_eq!(parse_signature_help(&json!({"signatures":[]})).unwrap(), None);
    }

    fn temp_file(name: &str, text: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("editor-lsp-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    #[test]
    fn definition_location_forms_and_disk_conversion() {
        let p = temp_file("def-target.rs", "😀fn target() {}\n");
        let uri = crate::text::path_to_uri(&p);
        let rng = json!({"start":{"line":0,"character":5},"end":{"line":0,"character":11}});
        let scalar = json!({"uri":uri,"range":rng});
        let expect = TextRange { start: (0, 4), end: (0, 10) };

        let one = parse_definition(&scalar, &no_docs).unwrap();
        assert_eq!(one, vec![Location { path: p.clone(), range: expect }]);

        let many = parse_definition(&json!([scalar.clone(), scalar.clone()]), &no_docs).unwrap();
        assert_eq!(many.len(), 2);

        let link = json!([{"originSelectionRange":rng,"targetUri":uri,"targetRange":rng,"targetSelectionRange":rng}]);
        let from_link = parse_definition(&link, &no_docs).unwrap();
        assert_eq!(from_link, one);

        assert!(parse_definition(&Value::Null, &no_docs).unwrap().is_empty());
        assert!(parse_definition(&json!([]), &no_docs).unwrap().is_empty());
        assert!(parse_definition(&json!(5), &no_docs).is_err());
    }

    #[test]
    fn definition_prefers_open_document_and_skips_non_file_uris() {
        let doc = Arc::new(DocText::new("😀x\n"));
        let lookup = move |u: &str| (u == "file:///nonexistent/open.rs").then(|| doc.clone());
        let v = json!([
            {"uri":"file:///nonexistent/open.rs","range":{"start":{"line":0,"character":2},"end":{"line":0,"character":3}}},
            {"uri":"untitled:Untitled-1","range":{"start":{"line":0,"character":0},"end":{"line":0,"character":1}}},
            {"uri":"file:///nonexistent/unreadable.rs","range":{"start":{"line":4,"character":9},"end":{"line":4,"character":10}}}
        ]);
        let locs = parse_definition(&v, &lookup).unwrap();
        assert_eq!(locs.len(), 2);
        assert_eq!(locs[0].range, TextRange { start: (0, 1), end: (0, 2) });
        // Unreadable file: columns pass through.
        assert_eq!(locs[1].range, TextRange { start: (4, 9), end: (4, 10) });
    }
}
