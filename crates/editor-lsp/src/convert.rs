//! Conversion of raw LSP JSON results into the plain editor types.
//!
//! `lsp-types` is used only here, to deserialize server payloads; none of its
//! types appear in the public API. Parsing is element-wise tolerant: one
//! malformed completion item or diagnostic does not discard the rest.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::text::{DocText, uri_to_path, utf16_to_char_col};
use crate::types::{
    CodeAction, Command, CompletionItem, CompletionKind, Diagnostic, FileEdit, Location,
    RenameTarget, ResourceOp, Severity, SignatureHelp, SignatureInfo, Symbol, SymbolKind,
    TextEdit, TextRange, WorkspaceEdit,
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
            is_snippet: it.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET),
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

/// Editor range (char columns) -> LSP range JSON (UTF-16 columns).
pub(crate) fn range_to_lsp(doc: Option<&DocText>, r: TextRange) -> Value {
    let (s, e) = match doc {
        Some(d) => (d.char_to_utf16(r.start), d.char_to_utf16(r.end)),
        None => (r.start, r.end),
    };
    json!({
        "start": {"line": s.0, "character": s.1},
        "end": {"line": e.0, "character": e.1}
    })
}

/// Editor diagnostic -> LSP diagnostic JSON for a code-action context. The
/// `code` is sent as a number when it is all digits (numeric codes were
/// stringified on the way in), otherwise as a string.
pub(crate) fn diagnostic_to_lsp(doc: Option<&DocText>, d: &Diagnostic) -> Value {
    let mut v = json!({
        "range": range_to_lsp(doc, d.range),
        "severity": match d.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
            Severity::Info => 3,
            Severity::Hint => 4,
        },
        "message": d.message,
    });
    if let Some(src) = &d.source {
        v["source"] = json!(src);
    }
    if let Some(code) = &d.code {
        v["code"] = match code.parse::<i64>() {
            Ok(n) if code.bytes().all(|b| b.is_ascii_digit()) => json!(n),
            _ => json!(code),
        };
    }
    v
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
    let mut cache = DocCache::new(lookup);
    let mut out = Vec::new();
    for (uri, range) in raw {
        let Some(path) = uri_to_path(&uri) else {
            continue;
        };
        let range = cache.range(&uri, &range);
        out.push(Location { path, range });
    }
    Ok(out)
}

/// Resolves the text needed to convert columns of other files: the open
/// document when there is one, otherwise the file read (once) from disk.
struct DocCache<'a> {
    lookup: DocLookup<'a>,
    disk: HashMap<PathBuf, Option<Arc<DocText>>>,
}

impl<'a> DocCache<'a> {
    fn new(lookup: DocLookup<'a>) -> Self {
        DocCache {
            lookup,
            disk: HashMap::new(),
        }
    }

    fn doc(&mut self, uri: &str) -> Option<Arc<DocText>> {
        if let Some(d) = (self.lookup)(uri) {
            return Some(d);
        }
        let path = uri_to_path(uri)?;
        self.disk
            .entry(path.clone())
            .or_insert_with(|| {
                std::fs::read_to_string(&path)
                    .ok()
                    .map(|t| Arc::new(DocText::new(&t)))
            })
            .clone()
    }

    /// Converts an LSP range in `uri`; unreadable documents pass through.
    fn range(&mut self, uri: &str, r: &lsp_types::Range) -> TextRange {
        let doc = self.doc(uri);
        convert_range(doc.as_deref(), r)
    }
}

fn convert_workspace_edit(we: lsp_types::WorkspaceEdit, cache: &mut DocCache<'_>) -> WorkspaceEdit {
    use lsp_types::{DocumentChangeOperation, DocumentChanges, OneOf, ResourceOp as Op};

    let mut out = WorkspaceEdit::default();
    fn add(
        out: &mut WorkspaceEdit,
        cache: &mut DocCache<'_>,
        uri: &str,
        version: Option<i32>,
        edits: Vec<lsp_types::TextEdit>,
    ) {
        let Some(path) = uri_to_path(uri) else {
            return;
        };
        let edits: Vec<TextEdit> = edits
            .into_iter()
            .map(|e| (cache.range(uri, &e.range), e.new_text))
            .collect();
        match out.files.iter_mut().find(|f| f.path == path) {
            Some(f) => {
                f.version = f.version.or(version);
                f.edits.extend(edits);
            }
            None => out.files.push(FileEdit {
                path,
                uri: uri.to_owned(),
                version,
                edits,
            }),
        }
    }

    // `documentChanges` takes precedence over `changes` (LSP spec).
    match we.document_changes {
        Some(dc) => {
            let ops: Vec<DocumentChangeOperation> = match dc {
                DocumentChanges::Edits(e) => {
                    e.into_iter().map(DocumentChangeOperation::Edit).collect()
                }
                DocumentChanges::Operations(o) => o,
            };
            for op in ops {
                match op {
                    DocumentChangeOperation::Edit(te) => {
                        let edits = te
                            .edits
                            .into_iter()
                            .map(|e| match e {
                                OneOf::Left(t) => t,
                                OneOf::Right(a) => a.text_edit,
                            })
                            .collect();
                        let version = te.text_document.version;
                        add(&mut out, cache, te.text_document.uri.as_str(), version, edits);
                    }
                    DocumentChangeOperation::Op(Op::Create(c)) => {
                        if let Some(path) = uri_to_path(c.uri.as_str()) {
                            out.resource_ops.push(ResourceOp::Create { path });
                        }
                    }
                    DocumentChangeOperation::Op(Op::Rename(r)) => {
                        if let (Some(old_path), Some(new_path)) =
                            (uri_to_path(r.old_uri.as_str()), uri_to_path(r.new_uri.as_str()))
                        {
                            out.resource_ops.push(ResourceOp::Rename { old_path, new_path });
                        }
                    }
                    DocumentChangeOperation::Op(Op::Delete(d)) => {
                        if let Some(path) = uri_to_path(d.uri.as_str()) {
                            out.resource_ops.push(ResourceOp::Delete { path });
                        }
                    }
                }
            }
        }
        None => {
            let mut changes: Vec<_> = we.changes.unwrap_or_default().into_iter().collect();
            changes.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str())); // deterministic order
            for (uri, edits) in changes {
                add(&mut out, cache, uri.as_str(), None, edits);
            }
        }
    }
    out
}

/// Parses a `WorkspaceEdit` (`changes` and/or `documentChanges`). Edits for
/// non-`file://` URIs are skipped.
pub(crate) fn parse_workspace_edit(
    v: &Value,
    lookup: DocLookup<'_>,
) -> Result<WorkspaceEdit, String> {
    let we: lsp_types::WorkspaceEdit =
        serde_json::from_value(v.clone()).map_err(|e| format!("bad workspace edit: {e}"))?;
    Ok(convert_workspace_edit(we, &mut DocCache::new(lookup)))
}

/// Parses a `textDocument/rename` result; `None` for null.
pub(crate) fn parse_rename(
    result: &Value,
    lookup: DocLookup<'_>,
) -> Result<Option<WorkspaceEdit>, String> {
    if result.is_null() {
        return Ok(None);
    }
    parse_workspace_edit(result, lookup).map(Some)
}

/// Parses a `textDocument/prepareRename` result (range, range with
/// placeholder, `defaultBehavior`, or null) for the document `uri`.
pub(crate) fn parse_prepare_rename(
    result: &Value,
    uri: &str,
    lookup: DocLookup<'_>,
) -> Result<Option<RenameTarget>, String> {
    use lsp_types::PrepareRenameResponse as P;
    if result.is_null() {
        return Ok(None);
    }
    let r: P = serde_json::from_value(result.clone())
        .map_err(|e| format!("bad prepareRename result: {e}"))?;
    let mut cache = DocCache::new(lookup);
    Ok(match r {
        P::Range(range) => Some(RenameTarget {
            range: Some(cache.range(uri, &range)),
            placeholder: None,
        }),
        P::RangeWithPlaceholder { range, placeholder } => Some(RenameTarget {
            range: Some(cache.range(uri, &range)),
            placeholder: Some(placeholder),
        }),
        P::DefaultBehavior { default_behavior } => default_behavior.then(RenameTarget::default),
    })
}

/// Parses a `TextEdit[]` result (formatting) for the document `uri`. Null is
/// an empty list; malformed elements are skipped.
pub(crate) fn parse_text_edits(
    result: &Value,
    uri: &str,
    lookup: DocLookup<'_>,
) -> Result<Vec<TextEdit>, String> {
    let items: &[Value] = match result {
        Value::Null => &[],
        Value::Array(a) => a,
        _ => return Err("unexpected formatting result shape".into()),
    };
    let mut cache = DocCache::new(lookup);
    Ok(items
        .iter()
        .filter_map(|v| serde_json::from_value::<lsp_types::TextEdit>(v.clone()).ok())
        .map(|e| (cache.range(uri, &e.range), e.new_text))
        .collect())
}

fn map_symbol_kind(k: lsp_types::SymbolKind) -> SymbolKind {
    use lsp_types::SymbolKind as K;
    match k {
        K::FILE => SymbolKind::File,
        K::MODULE => SymbolKind::Module,
        K::NAMESPACE => SymbolKind::Namespace,
        K::PACKAGE => SymbolKind::Package,
        K::CLASS => SymbolKind::Class,
        K::METHOD => SymbolKind::Method,
        K::PROPERTY => SymbolKind::Property,
        K::FIELD => SymbolKind::Field,
        K::CONSTRUCTOR => SymbolKind::Constructor,
        K::ENUM => SymbolKind::Enum,
        K::INTERFACE => SymbolKind::Interface,
        K::FUNCTION => SymbolKind::Function,
        K::VARIABLE => SymbolKind::Variable,
        K::CONSTANT => SymbolKind::Constant,
        K::STRING => SymbolKind::String,
        K::NUMBER => SymbolKind::Number,
        K::BOOLEAN => SymbolKind::Boolean,
        K::ARRAY => SymbolKind::Array,
        K::OBJECT => SymbolKind::Object,
        K::KEY => SymbolKind::Key,
        K::NULL => SymbolKind::Null,
        K::ENUM_MEMBER => SymbolKind::EnumMember,
        K::STRUCT => SymbolKind::Struct,
        K::EVENT => SymbolKind::Event,
        K::OPERATOR => SymbolKind::Operator,
        K::TYPE_PARAMETER => SymbolKind::TypeParameter,
        _ => SymbolKind::Other,
    }
}

fn flatten_symbol(
    s: lsp_types::DocumentSymbol,
    depth: usize,
    container: Option<&str>,
    cache: &mut DocCache<'_>,
    uri: &str,
    out: &mut Vec<Symbol>,
) {
    out.push(Symbol {
        kind: map_symbol_kind(s.kind),
        detail: s.detail,
        range: cache.range(uri, &s.range),
        selection_range: cache.range(uri, &s.selection_range),
        container: container.map(str::to_owned),
        depth,
        name: s.name.clone(),
    });
    for c in s.children.unwrap_or_default() {
        flatten_symbol(c, depth + 1, Some(&s.name), cache, uri, out);
    }
}

/// Parses a `textDocument/documentSymbol` result for the document `uri`:
/// hierarchical `DocumentSymbol[]`, flat `SymbolInformation[]` (decided per
/// element), or null. Hierarchies are flattened in pre-order.
pub(crate) fn parse_document_symbols(
    result: &Value,
    uri: &str,
    lookup: DocLookup<'_>,
) -> Result<Vec<Symbol>, String> {
    let items: &[Value] = match result {
        Value::Null => &[],
        Value::Array(a) => a,
        _ => return Err("unexpected documentSymbol result shape".into()),
    };
    let mut cache = DocCache::new(lookup);
    let mut out = Vec::new();
    for v in items {
        if v.get("selectionRange").is_some() {
            if let Ok(s) = serde_json::from_value::<lsp_types::DocumentSymbol>(v.clone()) {
                flatten_symbol(s, 0, None, &mut cache, uri, &mut out);
            }
        } else if let Ok(s) = serde_json::from_value::<lsp_types::SymbolInformation>(v.clone()) {
            // `location.uri` should be the requested document; convert with
            // whatever text belongs to the URI the server named.
            let range = cache.range(s.location.uri.as_str(), &s.location.range);
            out.push(Symbol {
                name: s.name,
                kind: map_symbol_kind(s.kind),
                detail: None,
                range,
                selection_range: range,
                container: s.container_name,
                depth: 0,
            });
        }
    }
    Ok(out)
}

fn convert_command(c: lsp_types::Command) -> Command {
    Command {
        title: c.title,
        command: c.command,
        arguments_json: c.arguments.map(|a| Value::Array(a).to_string()),
    }
}

/// Parses one entry of a code-action result (a `CodeAction` or a bare
/// `Command`). `None` when malformed.
fn parse_code_action_item(v: &Value, cache: &mut DocCache<'_>) -> Option<CodeAction> {
    if v.get("command").is_some_and(Value::is_string) {
        let c: lsp_types::Command = serde_json::from_value(v.clone()).ok()?;
        return Some(CodeAction {
            title: c.title.clone(),
            kind: None,
            is_preferred: false,
            disabled: None,
            edit: None,
            command: Some(convert_command(c)),
            resolve_token: None,
        });
    }
    let a: lsp_types::CodeAction = serde_json::from_value(v.clone()).ok()?;
    Some(CodeAction {
        title: a.title,
        kind: a.kind.map(|k| k.as_str().to_owned()),
        is_preferred: a.is_preferred.unwrap_or(false),
        disabled: a.disabled.map(|d| d.reason),
        edit: a.edit.map(|e| convert_workspace_edit(e, cache)),
        command: a.command.map(convert_command),
        resolve_token: None,
    })
}

/// Parses a `textDocument/codeAction` result. Each action is paired with its
/// raw JSON when it lacks an edit but carries `data` (i.e. it can be
/// resolved later); the caller assigns `resolve_token`s.
pub(crate) fn parse_code_actions(
    result: &Value,
    lookup: DocLookup<'_>,
) -> Result<Vec<(CodeAction, Option<Value>)>, String> {
    let items: &[Value] = match result {
        Value::Null => &[],
        Value::Array(a) => a,
        _ => return Err("unexpected codeAction result shape".into()),
    };
    let mut cache = DocCache::new(lookup);
    Ok(items
        .iter()
        .filter_map(|v| {
            let a = parse_code_action_item(v, &mut cache)?;
            let raw = (a.edit.is_none() && v.get("data").is_some()).then(|| v.clone());
            Some((a, raw))
        })
        .collect())
}

/// Parses a `codeAction/resolve` result.
pub(crate) fn parse_code_action_resolved(
    result: &Value,
    lookup: DocLookup<'_>,
) -> Result<CodeAction, String> {
    parse_code_action_item(result, &mut DocCache::new(lookup))
        .ok_or_else(|| "bad codeAction/resolve result".to_owned())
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
    fn insert_text_format_marks_snippets() {
        let v = json!([
            {"label":"for","insertText":"for ${1:i} in $0","insertTextFormat":2},
            {"label":"plain","insertText":"plain","insertTextFormat":1},
            {"label":"none"}
        ]);
        let items = parse_completion(&v, None).unwrap();
        assert_eq!(items.iter().map(|i| i.is_snippet).collect::<Vec<_>>(), [true, false, false]);
        assert_eq!(items[0].insert_text, "for ${1:i} in $0");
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

    // ---- actions ----

    fn rng(l: u32, a: u32, b: u32) -> Value {
        json!({"start":{"line":l,"character":a},"end":{"line":l,"character":b}})
    }

    /// One open document `file:///w/a.rs` with text `😀abcd`; chars 1..4 are
    /// UTF-16 2..5.
    fn emoji_lookup() -> impl Fn(&str) -> Option<Arc<DocText>> {
        let doc = Arc::new(DocText::new("😀abcd\n"));
        move |u: &str| (u == "file:///w/a.rs").then(|| doc.clone())
    }

    #[test]
    fn workspace_edit_changes_form_converts_utf16_and_sorts_files() {
        let v = json!({"changes":{
            "file:///w/z.rs": [{"range": rng(3, 1, 2), "newText": "zz"}],
            "file:///w/a.rs": [{"range": rng(0, 2, 5), "newText": "n"},
                               {"range": rng(0, 0, 0), "newText": "// "}],
            "untitled:1": [{"range": rng(0, 0, 0), "newText": "skipped"}]}});
        let we = parse_workspace_edit(&v, &emoji_lookup()).unwrap();
        assert!(we.resource_ops.is_empty());
        assert_eq!(we.files.len(), 2);
        assert_eq!(we.files[0].path, PathBuf::from("/w/a.rs"));
        assert_eq!(we.files[0].uri, "file:///w/a.rs");
        assert_eq!(we.files[0].version, None);
        assert_eq!(
            we.files[0].edits,
            vec![
                (TextRange { start: (0, 1), end: (0, 4) }, "n".to_string()),
                (TextRange::default(), "// ".to_string()),
            ]
        );
        // Unreadable file: columns pass through.
        assert_eq!(we.files[1].path, PathBuf::from("/w/z.rs"));
        assert_eq!(we.files[1].edits[0].0, TextRange { start: (3, 1), end: (3, 2) });
    }

    #[test]
    fn workspace_edit_document_changes_take_precedence_and_merge_files() {
        let v = json!({
            "changes": {"file:///w/ignored.rs": [{"range": rng(0, 0, 0), "newText": "x"}]},
            "documentChanges": [
                {"textDocument":{"uri":"file:///w/a.rs","version":4},
                 "edits":[{"range": rng(0, 2, 3), "newText": "A"},
                          {"range": rng(0, 3, 4), "newText": "B", "annotationId": "ann"}]},
                {"kind":"create","uri":"file:///w/new.rs"},
                {"textDocument":{"uri":"file:///w/a.rs","version":null},
                 "edits":[{"range": rng(0, 4, 5), "newText": "C"}]},
                {"kind":"rename","oldUri":"file:///w/o.rs","newUri":"file:///w/n.rs"},
                {"kind":"delete","uri":"file:///w/d.rs"}]});
        let we = parse_workspace_edit(&v, &emoji_lookup()).unwrap();
        assert_eq!(we.files.len(), 1);
        assert_eq!(we.files[0].version, Some(4));
        let texts: Vec<_> = we.files[0].edits.iter().map(|e| (e.0, e.1.as_str())).collect();
        assert_eq!(
            texts,
            vec![
                (TextRange { start: (0, 1), end: (0, 2) }, "A"),
                (TextRange { start: (0, 2), end: (0, 3) }, "B"),
                (TextRange { start: (0, 3), end: (0, 4) }, "C"),
            ]
        );
        assert_eq!(
            we.resource_ops,
            vec![
                ResourceOp::Create { path: PathBuf::from("/w/new.rs") },
                ResourceOp::Rename {
                    old_path: PathBuf::from("/w/o.rs"),
                    new_path: PathBuf::from("/w/n.rs")
                },
                ResourceOp::Delete { path: PathBuf::from("/w/d.rs") },
            ]
        );
    }

    #[test]
    fn rename_null_and_bad_edit() {
        assert_eq!(parse_rename(&Value::Null, &no_docs).unwrap(), None);
        assert!(parse_rename(&json!({"changes": 5}), &no_docs).is_err());
        let empty = parse_rename(&json!({}), &no_docs).unwrap().unwrap();
        assert_eq!(empty, WorkspaceEdit::default());
    }

    #[test]
    fn prepare_rename_shapes() {
        let lk = emoji_lookup();
        let uri = "file:///w/a.rs";
        let plain = parse_prepare_rename(&rng(0, 2, 5), uri, &lk).unwrap().unwrap();
        assert_eq!(
            plain,
            RenameTarget { range: Some(TextRange { start: (0, 1), end: (0, 4) }), placeholder: None }
        );
        let ph = json!({"range": rng(0, 2, 3), "placeholder": "a"});
        let ph = parse_prepare_rename(&ph, uri, &lk).unwrap().unwrap();
        assert_eq!(ph.placeholder.as_deref(), Some("a"));
        assert_eq!(ph.range, Some(TextRange { start: (0, 1), end: (0, 2) }));
        let def = parse_prepare_rename(&json!({"defaultBehavior": true}), uri, &lk).unwrap();
        assert_eq!(def, Some(RenameTarget::default()));
        assert_eq!(parse_prepare_rename(&json!({"defaultBehavior": false}), uri, &lk).unwrap(), None);
        assert_eq!(parse_prepare_rename(&Value::Null, uri, &lk).unwrap(), None);
        assert!(parse_prepare_rename(&json!("x"), uri, &lk).is_err());
    }

    #[test]
    fn text_edits_convert_and_skip_bad_items() {
        let v = json!([{"range": rng(0, 2, 5), "newText": "x"}, {"nope": 1}]);
        let edits = parse_text_edits(&v, "file:///w/a.rs", &emoji_lookup()).unwrap();
        assert_eq!(edits, vec![(TextRange { start: (0, 1), end: (0, 4) }, "x".to_string())]);
        assert!(parse_text_edits(&Value::Null, "u", &no_docs).unwrap().is_empty());
        assert!(parse_text_edits(&json!({}), "u", &no_docs).is_err());
    }

    #[test]
    fn document_symbols_hierarchical_flatten_with_utf16_conversion() {
        let v = json!([
            {"name":"Outer","kind":5,"detail":"d","range":rng(0,0,6),"selectionRange":rng(0,2,3),
             "children":[
                {"name":"inner","kind":6,"range":rng(0,3,5),"selectionRange":rng(0,4,5)},
                {"name":"inner2","kind":999,"range":rng(0,3,5),"selectionRange":rng(0,3,4),
                 "children":[{"name":"deep","kind":8,"range":rng(0,5,6),"selectionRange":rng(0,5,6)}]}]},
            {"name":"Next","kind":12,"range":rng(5,0,1),"selectionRange":rng(5,0,1)}]);
        let syms = parse_document_symbols(&v, "file:///w/a.rs", &emoji_lookup()).unwrap();
        let shape: Vec<_> = syms
            .iter()
            .map(|s| (s.name.as_str(), s.depth, s.container.as_deref()))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("Outer", 0, None),
                ("inner", 1, Some("Outer")),
                ("inner2", 1, Some("Outer")),
                ("deep", 2, Some("inner2")),
                ("Next", 0, None),
            ]
        );
        assert_eq!(syms[0].kind, SymbolKind::Class);
        assert_eq!(syms[0].detail.as_deref(), Some("d"));
        assert_eq!(syms[0].range, TextRange { start: (0, 0), end: (0, 5) });
        assert_eq!(syms[0].selection_range, TextRange { start: (0, 1), end: (0, 2) });
        assert_eq!(syms[1].kind, SymbolKind::Method);
        assert_eq!(syms[1].selection_range, TextRange { start: (0, 3), end: (0, 4) });
        assert_eq!(syms[2].kind, SymbolKind::Other);
        assert_eq!(syms[3].kind, SymbolKind::Field);
        // Line 5 does not exist in the document: passes through.
        assert_eq!(syms[4].range, TextRange { start: (5, 0), end: (5, 1) });
    }

    #[test]
    fn document_symbols_flat_symbol_information() {
        let uri = "file:///w/a.rs";
        let v = json!([
            {"name":"T","kind":23,"location":{"uri":uri,"range":rng(0,0,6)}},
            {"name":"f","kind":12,"containerName":"T","deprecated":true,
             "location":{"uri":uri,"range":rng(0,2,5)}},
            {"garbage": true}]);
        let syms = parse_document_symbols(&v, uri, &emoji_lookup()).unwrap();
        assert_eq!(syms.len(), 2);
        assert_eq!(syms[0].kind, SymbolKind::Struct);
        assert_eq!(syms[0].range, TextRange { start: (0, 0), end: (0, 5) });
        assert_eq!((syms[0].depth, &syms[0].container, &syms[0].detail), (0, &None, &None));
        assert_eq!(syms[1].container.as_deref(), Some("T"));
        assert_eq!(syms[1].kind, SymbolKind::Function);
        assert_eq!(syms[1].range, TextRange { start: (0, 1), end: (0, 4) });
        assert_eq!(syms[1].selection_range, syms[1].range);
        assert_eq!(syms[1].depth, 0);
    }

    #[test]
    fn document_symbols_mixed_null_and_bad_shape() {
        assert!(parse_document_symbols(&Value::Null, "u", &no_docs).unwrap().is_empty());
        assert!(parse_document_symbols(&json!([]), "u", &no_docs).unwrap().is_empty());
        assert!(parse_document_symbols(&json!(1), "u", &no_docs).is_err());
    }

    #[test]
    fn code_actions_literal_command_and_lazy_forms() {
        let v = json!([
            {"title":"Fix","kind":"quickfix","isPreferred":true,
             "edit":{"changes":{"file:///w/a.rs":[{"range":rng(0,2,5),"newText":"q"}]}},
             "command":{"title":"c","command":"k","arguments":[1,{"a":"b"}]}},
            {"title":"Bare","command":"bare.cmd","arguments":["x"]},
            {"title":"Lazy","kind":"refactor","data":{"k":1}},
            {"title":"Off","disabled":{"reason":"nope"}},
            {"title":"Plain, no data"},
            {"kind":"missing-title"}]);
        let got = parse_code_actions(&v, &emoji_lookup()).unwrap();
        assert_eq!(got.len(), 5);
        let (fix, raw) = &got[0];
        assert!(raw.is_none() && fix.is_preferred);
        assert_eq!(fix.kind.as_deref(), Some("quickfix"));
        assert_eq!(
            fix.edit.as_ref().unwrap().files[0].edits[0].0,
            TextRange { start: (0, 1), end: (0, 4) }
        );
        let c = fix.command.as_ref().unwrap();
        assert_eq!((c.title.as_str(), c.command.as_str()), ("c", "k"));
        assert_eq!(c.arguments_json.as_deref(), Some("[1,{\"a\":\"b\"}]"));

        let (bare, raw) = &got[1];
        assert!(raw.is_none() && bare.edit.is_none() && bare.kind.is_none());
        assert_eq!(bare.command.as_ref().unwrap().command, "bare.cmd");
        assert_eq!(bare.command.as_ref().unwrap().title, "Bare");

        let (lazy, raw) = &got[2];
        assert!(lazy.edit.is_none());
        assert_eq!(raw.as_ref().unwrap()["data"], json!({"k": 1}));
        assert_eq!(got[3].0.disabled.as_deref(), Some("nope"));
        assert!(got[4].1.is_none());
        assert!(parse_code_actions(&Value::Null, &no_docs).unwrap().is_empty());
        assert!(parse_code_actions(&json!("x"), &no_docs).is_err());

        let resolved = parse_code_action_resolved(
            &json!({"title":"Lazy","data":1,
                    "edit":{"changes":{"file:///w/a.rs":[{"range":rng(0,2,3),"newText":"r"}]}}}),
            &emoji_lookup(),
        )
        .unwrap();
        assert_eq!(resolved.edit.unwrap().files[0].edits[0].0.start, (0, 1));
        assert!(parse_code_action_resolved(&json!({"x": 1}), &no_docs).is_err());
    }

    #[test]
    fn requests_convert_ranges_and_diagnostics_to_utf16() {
        let doc = DocText::new("😀abcd\n");
        let r = TextRange { start: (0, 1), end: (0, 4) };
        assert_eq!(range_to_lsp(Some(&doc), r), rng(0, 2, 5));
        assert_eq!(range_to_lsp(None, r), rng(0, 1, 4));

        let mut d = Diagnostic {
            range: r,
            severity: Severity::Hint,
            message: "m".into(),
            source: Some("src".into()),
            code: Some("42".into()),
        };
        let j = diagnostic_to_lsp(Some(&doc), &d);
        assert_eq!(j["range"], rng(0, 2, 5));
        assert_eq!(j["severity"], 4);
        assert_eq!(j["code"], 42);
        assert_eq!(j["source"], "src");
        assert_eq!(j["message"], "m");
        // The JSON is a valid typed LSP diagnostic.
        serde_json::from_value::<lsp_types::Diagnostic>(j).unwrap();

        d.code = Some("E0308".into());
        d.source = None;
        d.severity = Severity::Error;
        let j = diagnostic_to_lsp(None, &d);
        assert_eq!(j["code"], "E0308");
        assert_eq!(j["severity"], 1);
        assert!(j.get("source").is_none());
        d.code = Some("-1x".into());
        assert_eq!(diagnostic_to_lsp(None, &d)["code"], "-1x");
        d.code = None;
        assert!(diagnostic_to_lsp(None, &d).get("code").is_none());
    }
}
