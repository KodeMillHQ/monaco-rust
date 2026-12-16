//! Everything the demo does that does not depend on a window: the content
//! (an editor or a diff), files, clipboard and language server.

use crate::files;
use crate::lsp_glue::LspGlue;
use editor_syntax::Lang;
use editor_view::{DiffView, EditorView, Frame, GlyphCache, InputEvent, PickerData, PickerItem, Theme, ViewEvent};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub enum Content {
    Edit(Box<EditorView>),
    Diff(Box<DiffView>),
}

pub struct Session {
    pub content: Content,
    path: Option<PathBuf>,
    lsp: LspGlue,
    root: PathBuf,
    quick_files: Vec<PathBuf>,
    clipboard: Option<arboard::Clipboard>,
    /// Used when there is no system clipboard (headless runs).
    local_clipboard: String,
    /// What was visible at the last repaint: (caret, hover box).
    fingerprint: (bool, bool),
    pub message: String,
}

/// What a `tick` found out.
pub struct Tick {
    /// Call `tick` again soon (blinking caret, pending hover, server polling).
    pub wake_soon: bool,
    pub redraw: bool,
}

fn read_text(path: &Path) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&std::fs::read(path)?).into_owned())
}

impl Session {
    pub fn new(width: f32, height: f32, scale: f32, use_system_clipboard: bool) -> Self {
        let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            content: Content::Edit(Box::new(EditorView::new("", scale, width, height))),
            path: None,
            lsp: LspGlue::new(root.clone()),
            root,
            quick_files: Vec::new(),
            clipboard: if use_system_clipboard { arboard::Clipboard::new().ok() } else { None },
            local_clipboard: String::new(),
            fingerprint: (false, false),
            message: String::new(),
        }
    }

    // ---- content ---------------------------------------------------------------

    pub fn open_file(&mut self, path: &Path, with_lsp: bool) {
        let text = match read_text(path) {
            Ok(t) => t,
            Err(e) => {
                self.message = format!("cannot open {}: {e}", path.display());
                return;
            }
        };
        let lang = Lang::from_path(path);
        let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.root = files::project_root(abs.parent().unwrap_or(Path::new(".")));
        let Content::Edit(view) = &mut self.content else { return };
        view.set_text(&text, lang);
        view.file_name = path.file_name().map_or_else(|| "untitled".into(), |n| n.to_string_lossy().into_owned());
        view.editor.doc.mark_saved();
        self.path = Some(path.to_path_buf());
        self.message.clear();
        if with_lsp {
            self.lsp = LspGlue::new(self.root.clone());
            self.lsp.open(view, Some(path), lang);
        }
    }

    pub fn open_diff(&mut self, a: &Path, b: &Path, width: f32, height: f32, scale: f32) {
        let (ta, tb) = match (read_text(a), read_text(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                self.message = format!("cannot read files for diff: {e}");
                return;
            }
        };
        let mut v = DiffView::new(&ta, &tb, scale, width, height);
        v.set_names(&a.display().to_string(), &b.display().to_string());
        v.set_language(Lang::from_path(b).or_else(|| Lang::from_path(a)));
        self.content = Content::Diff(Box::new(v));
        // Ctrl+S in an editable diff writes the right-hand file.
        self.path = Some(b.to_path_buf());
    }

    pub fn set_light(&mut self, light: bool) {
        let theme = if light { Theme::light() } else { Theme::dark() };
        match &mut self.content {
            Content::Edit(v) => v.set_theme(theme),
            Content::Diff(v) => v.set_theme(theme),
        }
    }

    pub fn set_size(&mut self, w: f32, h: f32) {
        match &mut self.content {
            Content::Edit(v) => v.set_size(w, h),
            Content::Diff(v) => v.set_size(w, h),
        }
    }

    pub fn set_scale(&mut self, s: f32) {
        match &mut self.content {
            Content::Edit(v) => v.set_scale(s),
            Content::Diff(v) => v.set_scale(s),
        }
    }

    pub fn line_height(&self) -> f32 {
        match &self.content {
            Content::Edit(v) => v.glyphs.metrics().line_height,
            Content::Diff(v) => v.glyphs.metrics().line_height,
        }
    }

    pub fn glyphs(&mut self) -> &mut GlyphCache {
        match &mut self.content {
            Content::Edit(v) => &mut v.glyphs,
            Content::Diff(v) => &mut v.glyphs,
        }
    }

    pub fn paint(&mut self) -> Frame {
        let frame = match &mut self.content {
            Content::Edit(v) => v.paint(),
            Content::Diff(v) => v.paint(),
        };
        self.fingerprint = self.look();
        frame
    }

    /// Where the IME candidate window should go: the caret rectangle.
    pub fn caret_rect(&self) -> Option<(f32, f32, f32, f32)> {
        match &self.content {
            Content::Edit(v) => {
                let r = v.caret_rect();
                Some((r.x, r.y, r.w.max(1.0), r.h))
            }
            Content::Diff(_) => None,
        }
    }

    pub fn title(&self) -> String {
        match &self.content {
            Content::Edit(v) => {
                let dirty = if v.editor.doc.is_dirty() && self.path.is_some() { "● " } else { "" };
                let mut t = format!("{dirty}{} — Kodemill Editor", v.file_name);
                for extra in [self.lsp.status.as_str(), self.message.as_str()] {
                    if !extra.is_empty() {
                        t.push_str(" — ");
                        t.push_str(extra);
                    }
                }
                t
            }
            Content::Diff(_) if self.message.is_empty() => "Diff — Kodemill Editor".to_string(),
            Content::Diff(_) => format!("Diff — Kodemill Editor — {}", self.message),
        }
    }

    // ---- input ---------------------------------------------------------------------

    pub fn input(&mut self, ev: InputEvent) {
        match &mut self.content {
            Content::Edit(v) => {
                v.handle(ev);
            }
            Content::Diff(v) => {
                v.handle(ev);
            }
        }
        self.process_events();
    }

    pub fn focus(&mut self, focused: bool) {
        self.input(InputEvent::Focus(focused));
    }

    fn get_clip(&mut self) -> String {
        self.clipboard.as_mut().and_then(|c| c.get_text().ok()).unwrap_or_else(|| self.local_clipboard.clone())
    }

    fn set_clip(&mut self, text: String) {
        if let Some(c) = self.clipboard.as_mut() {
            let _ = c.set_text(text.clone());
        }
        self.local_clipboard = text;
    }

    fn process_events(&mut self) {
        let events = match &mut self.content {
            Content::Edit(v) => v.drain_events(),
            Content::Diff(v) => v.drain_events(),
        };
        for ev in events {
            match ev {
                ViewEvent::SetClipboard(t) => self.set_clip(t),
                ViewEvent::RequestPaste => {
                    let t = self.get_clip();
                    match &mut self.content {
                        Content::Edit(v) => v.paste(&t),
                        Content::Diff(v) => v.paste(&t),
                    }
                }
                ViewEvent::TextChanged => self.lsp.text_changed(),
                ViewEvent::Save => self.save(),
                ViewEvent::RequestQuickOpen => self.quick_open(),
                ViewEvent::PickerChosen(i) => {
                    if let Some(rel) = self.quick_files.get(i).cloned() {
                        let p = self.root.join(rel);
                        self.open_file(&p, self.lsp.active() || true);
                    }
                }
                other => {
                    if let Content::Edit(v) = &self.content {
                        self.lsp.request(v, &other);
                    }
                }
            }
        }
    }

    fn save(&mut self) {
        if let Content::Diff(v) = &self.content {
            let Some(path) = self.path.clone().filter(|_| v.is_editable()) else { return };
            match std::fs::write(&path, v.modified_text()) {
                Ok(()) => self.message = format!("saved {}", path.display()),
                Err(e) => self.message = format!("save failed: {e}"),
            }
            return;
        }
        let Content::Edit(view) = &mut self.content else { return };
        let Some(path) = self.path.clone() else {
            self.message = "no file name: start the demo with a path to save".into();
            return;
        };
        match std::fs::write(&path, view.editor.text()) {
            Ok(()) => {
                view.editor.doc.mark_saved();
                self.message.clear();
                self.lsp.saved(view);
            }
            Err(e) => self.message = format!("save failed: {e}"),
        }
    }

    fn quick_open(&mut self) {
        self.quick_files = files::list(&self.root);
        let items: Vec<PickerItem> = self
            .quick_files
            .iter()
            .enumerate()
            .map(|(i, rel)| PickerItem {
                label: rel.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                detail: rel.parent().map(|p| p.display().to_string()).unwrap_or_default(),
                data: PickerData::Custom(i),
            })
            .collect();
        if let Content::Edit(v) = &mut self.content {
            v.open_picker("Go to file", items);
        }
    }

    // ---- time -----------------------------------------------------------------------

    fn look(&self) -> (bool, bool) {
        match &self.content {
            Content::Edit(v) => (v.cursor_visible(), v.hover.is_some()),
            Content::Diff(_) => (false, false),
        }
    }

    pub fn tick(&mut self, now: Instant) -> Tick {
        let mut redraw = false;
        let mut wake = false;
        if let Content::Edit(view) = &mut self.content {
            wake = view.tick(now);
            self.lsp.flush(view, false);
            let out = self.lsp.pump(view);
            redraw |= out.redraw;
            wake |= self.lsp.active();
            if let Some((path, (line, col))) = out.jump {
                let abs = if path.is_absolute() { path } else { self.root.join(path) };
                let same = self.path.as_ref().and_then(|p| p.canonicalize().ok()) == abs.canonicalize().ok();
                if !same {
                    self.open_file(&abs, true);
                }
                if let Content::Edit(v) = &mut self.content {
                    let off = v.editor.buffer().position_to_offset(editor_core::Position { line, col });
                    v.jump_to(off);
                }
                redraw = true;
            }
        }
        self.process_events();
        redraw |= self.look() != self.fingerprint;
        Tick { wake_soon: wake, redraw }
    }

    pub fn shutdown(&mut self) {
        self.lsp.shutdown();
    }
}
