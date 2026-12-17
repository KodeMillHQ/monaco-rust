//! Connects `EditorView` events to a language server (`editor-lsp`).

use editor_core::Position;
use editor_lsp::{
    CodeAction, CompletionItem, CompletionKind, Diagnostic, Location, LspClient, LspEvent, RequestId, Severity as LspSeverity, SignatureHelp, Symbol, TextEdit, TextRange, WorkspaceEdit,
    path_to_uri, server_for_language,
};
use editor_syntax::Lang;
use editor_view::{CompletionEntry, EditorView, Severity, SignatureInfoView, ViewDiagnostic, ViewEvent, ViewSymbol};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The LSP language id of a file: from its syntax language when it has one,
/// otherwise from its name, for languages the editor has no colouring for but
/// the tools folder has a server for (YAML, Dockerfile, Java, Kotlin, C#,
/// Terraform, Dart).
pub fn language_id(path: &Path, lang: Option<Lang>) -> Option<&'static str> {
    if let Some(l) = lang {
        return Some(l.id());
    }
    let name = path.file_name()?.to_str()?;
    if name == "Dockerfile" || name.starts_with("Dockerfile.") || name.ends_with(".dockerfile") {
        return Some("dockerfile");
    }
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "yaml" | "yml" => "yaml",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "cs" => "csharp",
        "tf" | "tfvars" => "terraform",
        "dart" => "dart",
        _ => return None,
    })
}

/// Wait this long after the last edit before sending the new text.
const SYNC_DELAY: Duration = Duration::from_millis(120);

enum Pending {
    Completion,
    Hover { offset: usize },
    Signature,
    Definition,
    Rename,
    References,
    Peek,
    CodeActions,
    Format,
    Symbols,
    Resolve,
}

/// What the app should do after pumping server events.
#[derive(Default)]
pub struct Outcome {
    pub redraw: bool,
    /// A go-to-definition result: open this file and put the caret at (line, col).
    pub jump: Option<(PathBuf, (usize, usize))>,
    /// Results the session has to act on (it owns files, pickers and tabs).
    pub followups: Vec<Followup>,
}

/// What a server answer asks the session to do.
pub enum Followup {
    /// Apply these edits (rename, quick fix, server-initiated).
    Edit(WorkspaceEdit),
    References(Vec<Location>),
    Peek(Location),
    Actions(Vec<CodeAction>),
    Notice(String),
}

pub struct LspGlue {
    client: Option<LspClient>,
    lang_id: Option<&'static str>,
    root: PathBuf,
    uri: Option<String>,
    version: i32,
    pending: HashMap<RequestId, Pending>,
    dirty_since: Option<Instant>,
    /// Latest diagnostics, kept to send along with code-action requests.
    last_diagnostics: Vec<Diagnostic>,
    /// Start this server instead of the one known for the language (tests).
    server_override: Option<editor_lsp::ServerTemplate>,
    /// Shown in the window title.
    pub status: String,
}

impl LspGlue {
    pub fn new(root: PathBuf) -> Self {
        Self { client: None, lang_id: None, root, uri: None, version: 0, pending: HashMap::new(), dirty_since: None, last_diagnostics: Vec::new(), server_override: None, status: String::new() }
    }

    #[cfg(test)]
    pub fn set_server_override(&mut self, t: editor_lsp::ServerTemplate) {
        self.server_override = Some(t);
    }

    pub fn active(&self) -> bool {
        self.client.is_some()
    }

    /// A new document was loaded into the view.
    pub fn open(&mut self, view: &mut EditorView, path: Option<&Path>, lang: Option<Lang>) {
        self.close_document();
        view.features = Default::default();
        let Some((path, id)) = path.and_then(|p| Some((p, language_id(p, lang)?))) else {
            self.status.clear();
            return;
        };
        if self.lang_id != Some(id) {
            self.stop();
            self.start(id);
        }
        let (Some(client), Some(abs)) = (&self.client, path.canonicalize().ok().or_else(|| Some(path.to_path_buf()))) else { return };
        let uri = path_to_uri(&abs);
        match client.did_open(&uri, id, &view.editor.text()) {
            Ok(v) => {
                self.version = v;
                self.uri = Some(uri);
                self.apply_capabilities(view);
            }
            Err(e) => self.status = format!("LSP: {e}"),
        }
    }

    fn start(&mut self, lang_id: &'static str) {
        self.lang_id = Some(lang_id);
        // servers come from the editor's tools folder, never from PATH
        let template = match self.server_override.clone() {
            Some(t) => t,
            None => match server_for_language(lang_id, &self.root) {
                Ok(t) => t,
                Err(e) => {
                    self.status = format!("LSP: {e}");
                    return;
                }
            },
        };
        let name = template.command.clone();
        match LspClient::spawn(template.with_root(self.root.clone())) {
            Ok(c) => {
                self.client = Some(c);
                self.status = format!("LSP: {name} starting");
            }
            Err(e) => self.status = format!("LSP: {name} failed: {e}"),
        }
    }

    fn stop(&mut self) {
        if let Some(c) = self.client.take() {
            let _ = c.shutdown();
        }
        self.lang_id = None;
        self.status.clear();
    }

    fn apply_capabilities(&self, view: &mut EditorView) {
        let Some(c) = &self.client else { return };
        let f = &mut view.features;
        f.completion = true;
        f.hover = true;
        f.signature = true;
        f.definition = true;
        f.rename = true;
        f.references = true;
        f.code_actions = true;
        f.format = true;
        f.symbols = true;
        f.completion_triggers = c.completion_trigger_characters().iter().filter_map(|s| s.chars().next()).collect();
        f.signature_triggers = c.signature_trigger_characters().iter().filter_map(|s| s.chars().next()).collect();
    }

    fn close_document(&mut self) {
        if let (Some(c), Some(uri)) = (&self.client, self.uri.take()) {
            let _ = c.did_close(&uri);
        }
        self.pending.clear();
        self.dirty_since = None;
    }

    pub fn text_changed(&mut self) {
        if self.uri.is_some() {
            self.dirty_since = Some(Instant::now());
        }
    }

    /// Send pending edits if they are old enough (or `force`).
    pub fn flush(&mut self, view: &EditorView, force: bool) {
        let Some(since) = self.dirty_since else { return };
        if !force && since.elapsed() < SYNC_DELAY {
            return;
        }
        if let (Some(c), Some(uri)) = (&self.client, &self.uri) {
            if let Ok(v) = c.did_change(uri, &view.editor.text()) {
                self.version = v;
            }
        }
        self.dirty_since = None;
    }

    pub fn saved(&mut self, view: &EditorView) {
        self.flush(view, true);
        if let (Some(c), Some(uri)) = (&self.client, &self.uri) {
            let _ = c.did_save(uri);
        }
    }

    /// Handle a view event that needs the server. Returns true if it did.
    pub fn request(&mut self, view: &EditorView, ev: &ViewEvent) -> bool {
        let offset = match ev {
            ViewEvent::RequestCompletion { offset, .. }
            | ViewEvent::RequestHover { offset }
            | ViewEvent::RequestSignatureHelp { offset }
            | ViewEvent::RequestDefinition { offset }
            | ViewEvent::RequestRename { offset, .. }
            | ViewEvent::RequestReferences { offset }
            | ViewEvent::RequestPeek { offset } => *offset,
            ViewEvent::RequestCodeActions { start, .. } => *start,
            ViewEvent::RequestFormat { .. } | ViewEvent::RequestSymbols => 0,
            _ => return false,
        };
        self.flush(view, true);
        let (Some(c), Some(uri)) = (&self.client, self.uri.clone()) else { return true };
        let p = view.editor.buffer().offset_to_position(offset);
        let pos = (p.line, p.col);
        match ev {
            ViewEvent::RequestCompletion { .. } => {
                self.pending.insert(c.completion(&uri, pos), Pending::Completion);
            }
            ViewEvent::RequestHover { .. } => {
                self.pending.insert(c.hover(&uri, pos), Pending::Hover { offset });
            }
            ViewEvent::RequestSignatureHelp { .. } => {
                self.pending.insert(c.signature_help(&uri, pos), Pending::Signature);
            }
            ViewEvent::RequestDefinition { .. } => {
                self.pending.insert(c.definition(&uri, pos), Pending::Definition);
            }
            ViewEvent::RequestPeek { .. } => {
                self.pending.insert(c.definition(&uri, pos), Pending::Peek);
            }
            ViewEvent::RequestRename { new_name, .. } => {
                self.pending.insert(c.rename(&uri, pos, new_name), Pending::Rename);
            }
            ViewEvent::RequestReferences { .. } => {
                self.pending.insert(c.references(&uri, pos, true), Pending::References);
            }
            ViewEvent::RequestCodeActions { start, end } => {
                let buf = view.editor.buffer();
                let (a, b) = (buf.offset_to_position(*start), buf.offset_to_position(*end));
                let range = TextRange { start: (a.line, a.col), end: (b.line, b.col) };
                let diags: Vec<Diagnostic> = self
                    .last_diagnostics
                    .iter()
                    .filter(|d| d.range.start <= range.end && range.start <= d.range.end)
                    .cloned()
                    .collect();
                self.pending.insert(c.code_action(&uri, range, &diags), Pending::CodeActions);
            }
            ViewEvent::RequestFormat { range } => {
                let tab = view.editor.config.tab_size as u32;
                let id = match range {
                    None => c.formatting(&uri, tab, true),
                    Some((a, b)) => {
                        let buf = view.editor.buffer();
                        let (pa, pb) = (buf.offset_to_position(*a), buf.offset_to_position(*b));
                        c.range_formatting(&uri, TextRange { start: (pa.line, pa.col), end: (pb.line, pb.col) }, tab, true)
                    }
                };
                self.pending.insert(id, Pending::Format);
            }
            ViewEvent::RequestSymbols => {
                self.pending.insert(c.document_symbols(&uri), Pending::Symbols);
            }
            _ => return false,
        }
        true
    }

    /// Ask the server to fill in the edit of a code action that came without one.
    pub fn resolve(&mut self, action: &CodeAction) {
        if let Some(c) = &self.client {
            self.pending.insert(c.resolve_code_action(action), Pending::Resolve);
        }
    }


    /// Drain server events into the view.
    pub fn pump(&mut self, view: &mut EditorView) -> Outcome {
        let mut out = Outcome::default();
        while let Some(ev) = self.client.as_ref().and_then(LspClient::poll) {
            match ev {
                LspEvent::Ready => {
                    self.status = format!("LSP: {} ready", self.lang_id.unwrap_or("?"));
                    self.apply_capabilities(view);
                    out.redraw = true;
                }
                LspEvent::Diagnostics { uri, version, items } => {
                    if Some(&uri) != self.uri.as_ref() || version.is_some_and(|v| v < self.version) || self.dirty_since.is_some() {
                        continue;
                    }
                    view.set_diagnostics(items.iter().map(|d| to_view_diagnostic(view, d)).collect());
                    self.last_diagnostics = items;
                    out.redraw = true;
                }
                LspEvent::Completion { id, items } => {
                    if self.pending.remove(&id).is_some() {
                        let entries = items.iter().map(|i| to_entry(view, i)).collect();
                        view.set_completions(entries);
                        out.redraw = true;
                    }
                }
                LspEvent::Hover { id, text } => {
                    if let Some(Pending::Hover { offset }) = self.pending.remove(&id) {
                        view.set_hover_text(offset, text.map(|t| clean_markdown(&t)).filter(|t| !t.is_empty()));
                        out.redraw = true;
                    }
                }
                LspEvent::SignatureHelp { id, help } => {
                    if self.pending.remove(&id).is_some() {
                        view.set_signature(help.as_ref().and_then(to_signature));
                        out.redraw = true;
                    }
                }
                LspEvent::Definition { id, locations } => match self.pending.remove(&id) {
                    Some(Pending::Peek) => out.followups.push(match locations.into_iter().next() {
                        Some(l) => Followup::Peek(l),
                        None => Followup::Notice("No definition found.".into()),
                    }),
                    Some(_) => out.jump = locations.first().map(|l| (l.path.clone(), l.range.start)),
                    None => {}
                },
                LspEvent::Rename { id, edit } => {
                    if self.pending.remove(&id).is_some() {
                        out.followups.push(match edit {
                            Some(e) if !e.files.is_empty() => Followup::Edit(e),
                            _ => Followup::Notice("Nothing to rename here.".into()),
                        });
                    }
                }
                LspEvent::References { id, locations } => {
                    if self.pending.remove(&id).is_some() {
                        out.followups.push(if locations.is_empty() { Followup::Notice("No references found.".into()) } else { Followup::References(locations) });
                    }
                }
                LspEvent::CodeActions { id, actions } => {
                    if self.pending.remove(&id).is_some() {
                        out.followups.push(if actions.is_empty() { Followup::Notice("No quick fixes available.".into()) } else { Followup::Actions(actions) });
                    }
                }
                LspEvent::CodeActionResolved { id, action } => {
                    if self.pending.remove(&id).is_some() {
                        out.followups.push(match action.edit {
                            Some(e) => Followup::Edit(e),
                            None => Followup::Notice("That action needs a server command, which the demo does not run.".into()),
                        });
                    }
                }
                LspEvent::Formatting { id, edits } => {
                    if self.pending.remove(&id).is_some() {
                        let list = edits_to_offsets(view, &edits);
                        if list.is_empty() {
                            view.notify("Already formatted.");
                        } else if !view.apply_text_edits(list) {
                            view.notify("Could not apply the formatting edits.");
                        }
                        out.redraw = true;
                    }
                }
                LspEvent::DocumentSymbols { id, symbols } => {
                    if self.pending.remove(&id).is_some() {
                        view.show_symbols(to_view_symbols(view, &symbols));
                        out.redraw = true;
                    }
                }
                LspEvent::ApplyEdit { edit, .. } => out.followups.push(Followup::Edit(edit)),
                LspEvent::RequestFailed { id, .. } => {
                    if self.pending.remove(&id).is_some() {
                        view.notify("The language server could not do that.");
                        out.redraw = true;
                    }
                }
                LspEvent::Exited { .. } => {
                    self.status = "LSP: server exited".into();
                    self.client = None;
                    self.lang_id = None;
                    view.features = Default::default();
                    out.redraw = true;
                }
                _ => {}
            }
        }
        out
    }

    pub fn shutdown(&mut self) {
        self.close_document();
        self.stop();
    }
}

fn offset_of(view: &EditorView, pos: (usize, usize)) -> usize {
    view.editor.buffer().position_to_offset(Position { line: pos.0, col: pos.1 })
}

fn to_view_diagnostic(view: &EditorView, d: &Diagnostic) -> ViewDiagnostic {
    ViewDiagnostic {
        start: offset_of(view, d.range.start),
        end: offset_of(view, d.range.end),
        severity: match d.severity {
            LspSeverity::Error => Severity::Error,
            LspSeverity::Warning => Severity::Warning,
            LspSeverity::Info => Severity::Info,
            LspSeverity::Hint => Severity::Hint,
        },
        message: d.message.clone(),
        source: d.source.clone().unwrap_or_default(),
    }
}

/// Server edits (char columns) as `(start, end, text)` char offsets of the view.
pub fn edits_to_offsets(view: &EditorView, edits: &[TextEdit]) -> Vec<(usize, usize, String)> {
    edits.iter().map(|(r, t)| (offset_of(view, r.start), offset_of(view, r.end), t.clone())).collect()
}

fn to_view_symbols(view: &EditorView, symbols: &[Symbol]) -> Vec<ViewSymbol> {
    symbols
        .iter()
        .map(|s| ViewSymbol {
            name: s.name.clone(),
            kind: format!("{:?}", s.kind).to_lowercase(),
            start: offset_of(view, s.selection_range.start),
            end: offset_of(view, s.range.end),
            depth: s.depth,
        })
        .collect()
}

fn kind_letter(k: CompletionKind) -> char {
    use CompletionKind as K;
    match k {
        K::Method | K::Function | K::Constructor => 'f',
        K::Variable | K::Constant | K::Value => 'v',
        K::Field | K::Property => 'p',
        K::Class | K::Struct => 'c',
        K::Interface => 'i',
        K::Enum | K::EnumMember => 'e',
        K::Keyword | K::Operator => 'k',
        K::Snippet => 's',
        K::Module | K::File | K::Folder => 'm',
        _ => 't',
    }
}

fn to_entry(view: &EditorView, i: &CompletionItem) -> CompletionEntry {
    let (insert_text, replace) = match &i.text_edit {
        Some((range, text)) => (text.clone(), Some((offset_of(view, range.start), offset_of(view, range.end)))),
        None => (i.insert_text.clone(), None),
    };
    CompletionEntry {
        label: i.label.clone(),
        detail: i.detail.clone().unwrap_or_default(),
        kind: kind_letter(i.kind),
        insert_text,
        filter_text: i.filter_text.clone(),
        sort_text: i.sort_text.clone(),
        replace,
        snippet: i.is_snippet,
    }
}

fn to_signature(h: &SignatureHelp) -> Option<SignatureInfoView> {
    let sig = h.signatures.get(h.active_signature).or(h.signatures.first())?;
    Some(SignatureInfoView {
        label: sig.label.clone(),
        active: sig.parameters.get(h.active_parameter).copied(),
        documentation: sig.documentation.clone().unwrap_or_default(),
        index: h.active_signature.min(h.signatures.len() - 1),
        count: h.signatures.len(),
    })
}

/// Hover text arrives as markdown; the view shows plain text, so drop the
/// code-fence lines and surrounding blank lines.
pub fn clean_markdown(md: &str) -> String {
    let lines: Vec<&str> = md.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
    lines.join("\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_fences_are_dropped() {
        assert_eq!(clean_markdown("```rust\nfn main()\n```\n\nEntry point."), "fn main()\n\nEntry point.");
        assert_eq!(clean_markdown("  \n"), "");
    }

    #[test]
    fn completion_kinds_map_to_letters() {
        assert_eq!(kind_letter(CompletionKind::Method), 'f');
        assert_eq!(kind_letter(CompletionKind::Struct), 'c');
        assert_eq!(kind_letter(CompletionKind::Other), 't');
    }
}

#[cfg(test)]
mod language_id_tests {
    use super::*;

    #[test]
    fn files_without_syntax_colouring_still_find_their_server() {
        let id = |p: &str, l: Option<Lang>| language_id(Path::new(p), l);
        assert_eq!(id("a/b/config.yml", None), Some("yaml"));
        assert_eq!(id("ci.yaml", None), Some("yaml"));
        assert_eq!(id("Dockerfile", None), Some("dockerfile"));
        assert_eq!(id("Dockerfile.dev", None), Some("dockerfile"));
        assert_eq!(id("app.dockerfile", None), Some("dockerfile"));
        assert_eq!(id("Main.java", None), Some("java"));
        assert_eq!(id("build.gradle.kts", None), Some("kotlin"));
        assert_eq!(id("Program.cs", None), Some("csharp"));
        assert_eq!(id("main.tf", None), Some("terraform"));
        assert_eq!(id("main.dart", None), Some("dart"));
        assert_eq!(id("notes.txt", None), None);
        assert_eq!(id("Makefile", None), None);
    }

    #[test]
    fn a_syntax_language_keeps_its_own_id() {
        assert_eq!(language_id(Path::new("x.rs"), Some(Lang::Rust)), Some("rust"));
        assert_eq!(language_id(Path::new("x.sh"), Some(Lang::Bash)), Some("shellscript"));
    }
}
