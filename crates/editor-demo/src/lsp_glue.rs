//! Connects `EditorView` events to a language server (`editor-lsp`).

use editor_core::Position;
use editor_lsp::{
    CompletionItem, CompletionKind, Diagnostic, LspClient, LspEvent, RequestId, Severity as LspSeverity, SignatureHelp, path_to_uri, server_for_language, which,
};
use editor_syntax::Lang;
use editor_view::{CompletionEntry, EditorView, Severity, SignatureInfoView, ViewDiagnostic, ViewEvent};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Wait this long after the last edit before sending the new text.
const SYNC_DELAY: Duration = Duration::from_millis(120);

enum Pending {
    Completion,
    Hover { offset: usize },
    Signature,
    Definition,
}

/// What the app should do after pumping server events.
#[derive(Default)]
pub struct Outcome {
    pub redraw: bool,
    /// A go-to-definition result: open this file and put the caret at (line, col).
    pub jump: Option<(PathBuf, (usize, usize))>,
}

pub struct LspGlue {
    client: Option<LspClient>,
    lang_id: Option<&'static str>,
    root: PathBuf,
    uri: Option<String>,
    version: i32,
    pending: HashMap<RequestId, Pending>,
    dirty_since: Option<Instant>,
    /// Shown in the window title.
    pub status: String,
}

impl LspGlue {
    pub fn new(root: PathBuf) -> Self {
        Self { client: None, lang_id: None, root, uri: None, version: 0, pending: HashMap::new(), dirty_since: None, status: String::new() }
    }

    pub fn active(&self) -> bool {
        self.client.is_some()
    }

    /// A new document was loaded into the view.
    pub fn open(&mut self, view: &mut EditorView, path: Option<&Path>, lang: Option<Lang>) {
        self.close_document();
        view.features = Default::default();
        let (Some(path), Some(lang)) = (path, lang) else {
            self.status.clear();
            return;
        };
        let id = lang.id();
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
        let Some(template) = server_for_language(lang_id) else {
            self.status = format!("LSP: no server known for {lang_id}");
            return;
        };
        if which(&template.command).is_none() {
            self.status = format!("LSP: {} not installed", template.command);
            return;
        }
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
            ViewEvent::RequestCompletion { offset, .. } | ViewEvent::RequestHover { offset } | ViewEvent::RequestSignatureHelp { offset } | ViewEvent::RequestDefinition { offset } => *offset,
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
            _ => {
                self.pending.insert(c.definition(&uri, pos), Pending::Definition);
            }
        }
        true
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
                LspEvent::Definition { id, locations } => {
                    if self.pending.remove(&id).is_some() {
                        out.jump = locations.first().map(|l| (l.path.clone(), l.range.start));
                    }
                }
                LspEvent::RequestFailed { id, .. } => {
                    self.pending.remove(&id);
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
