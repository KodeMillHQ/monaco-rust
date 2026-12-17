//! Everything the demo does that does not depend on a window: the open
//! documents (editors and diffs in tabs), files, clipboard and language servers.

use crate::files;
use crate::lsp_glue::{Followup, LspGlue, edits_to_offsets};
use editor_core::{Buffer, Edit, Position};
use editor_lsp::{CodeAction, Location, TextEdit, WorkspaceEdit};
use editor_syntax::Lang;
use editor_view::{DiffView, EditorView, Frame, GlyphCache, InputEvent, Key, Mods, MouseButton, PeekData, PickerData, PickerItem, TabBar, TabHit, TabInfo, Theme, ViewEvent};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub enum Content {
    Edit(Box<EditorView>),
    Diff(Box<DiffView>),
}

struct Tab {
    content: Content,
    path: Option<PathBuf>,
    lsp: LspGlue,
    /// Where Enter in the peek panel goes.
    peek_target: Option<Location>,
}

/// What a custom picker (the one the host opened) is listing.
enum PickerKind {
    Files,
    References(Vec<Location>),
    Actions(Vec<CodeAction>),
}

pub struct Session {
    tabs: Vec<Tab>,
    active: usize,
    bar: TabBar,
    width: f32,
    height: f32,
    scale: f32,
    light: bool,
    root: PathBuf,
    quick_files: Vec<PathBuf>,
    picker_kind: Option<PickerKind>,
    clipboard: Option<arboard::Clipboard>,
    /// Used when there is no system clipboard (headless runs).
    local_clipboard: String,
    /// What was visible at the last repaint: (caret, hover box).
    fingerprint: (bool, bool),
    /// Last mouse position (window coordinates), for wheel routing.
    mouse: (f32, f32),
    /// A dirty tab that Ctrl+W was pressed on once.
    close_armed: Option<usize>,
    /// Test seam: launch this server for every document.
    #[cfg(test)]
    server_override: Option<editor_lsp::ServerTemplate>,
    pub message: String,
    ligatures: bool,
    fonts: Vec<Vec<u8>>,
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

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

impl Session {
    pub fn new(width: f32, height: f32, scale: f32, use_system_clipboard: bool) -> Self {
        let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut s = Self {
            tabs: Vec::new(),
            active: 0,
            bar: TabBar::default(),
            width,
            height,
            scale,
            light: false,
            root,
            quick_files: Vec::new(),
            picker_kind: None,
            clipboard: if use_system_clipboard { arboard::Clipboard::new().ok() } else { None },
            local_clipboard: String::new(),
            fingerprint: (false, false),
            mouse: (0.0, 0.0),
            close_armed: None,
            #[cfg(test)]
            server_override: None,
            message: String::new(),
            ligatures: false,
            fonts: Vec::new(),
        };
        s.push_untitled();
        s
    }

    // ---- tabs ------------------------------------------------------------------

    fn tab_h(&self) -> f32 {
        TabBar::height(self.glyphs_ref(), self.scale)
    }

    fn glyphs_ref(&self) -> &GlyphCache {
        match &self.tabs[self.active].content {
            Content::Edit(v) => &v.glyphs,
            Content::Diff(v) => &v.glyphs,
        }
    }

    fn view_height(&self) -> f32 {
        (self.height - self.tab_h()).max(1.0)
    }

    /// Add font files (TTF/OTF bytes) and use the first one's family in every tab.
    pub fn set_fonts(&mut self, fonts: Vec<Vec<u8>>) {
        self.fonts = fonts;
        let fonts = self.fonts.clone();
        for t in &mut self.tabs {
            if let Content::Edit(v) = &mut t.content {
                v.set_fonts(None, fonts.clone());
            }
        }
    }

    pub fn set_ligatures(&mut self, on: bool) {
        self.ligatures = on;
        for t in &mut self.tabs {
            if let Content::Edit(v) = &mut t.content {
                v.options.ligatures = on;
            }
        }
    }

    fn make_edit_tab(&self) -> Tab {
        let mut v = EditorView::new("", self.scale, self.width, self.view_height_guess());
        v.options.ligatures = self.ligatures;
        if !self.fonts.is_empty() {
            v.set_fonts(None, self.fonts.clone());
        }
        v.set_theme(if self.light { Theme::light() } else { Theme::dark() });
        Tab { content: Content::Edit(Box::new(v)), path: None, lsp: self.new_glue(), peek_target: None }
    }

    fn new_glue(&self) -> LspGlue {
        #[allow(unused_mut)]
        let mut g = LspGlue::new(self.root.clone());
        #[cfg(test)]
        if let Some(t) = &self.server_override {
            g.set_server_override(t.clone());
        }
        g
    }

    /// Height for a view created before any tab exists (the bar height needs a font).
    fn view_height_guess(&self) -> f32 {
        if self.tabs.is_empty() { self.height } else { self.view_height() }
    }

    fn push_untitled(&mut self) {
        let tab = self.make_edit_tab();
        self.tabs.push(tab);
        self.activate(self.tabs.len() - 1);
        self.set_size(self.width, self.height);
    }

    fn activate(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.active = i;
            self.close_armed = None;
            self.refresh_bar();
        }
    }

    fn refresh_bar(&mut self) {
        self.bar.tabs = self
            .tabs
            .iter()
            .map(|t| match &t.content {
                Content::Edit(v) => TabInfo { title: v.file_name.clone(), dirty: v.editor.doc.is_dirty() },
                Content::Diff(_) => TabInfo { title: "diff".into(), dirty: false },
            })
            .collect();
        self.bar.active = self.active;
        let w = self.width;
        let scale = self.scale;
        let g = match &self.tabs[self.active].content {
            Content::Edit(v) => &v.glyphs,
            Content::Diff(v) => &v.glyphs,
        };
        self.bar.ensure_visible(g, scale, w);
    }

    #[cfg(test)]
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    #[cfg(test)]
    pub fn active_tab(&self) -> usize {
        self.active
    }

    pub fn next_tab(&mut self, forward: bool) {
        let n = self.tabs.len();
        self.activate((self.active + if forward { 1 } else { n - 1 }) % n);
    }

    /// Close tab `i`; a tab with unsaved changes needs a second request.
    pub fn close_tab(&mut self, i: usize) {
        let Some(tab) = self.tabs.get(i) else { return };
        let dirty = matches!(&tab.content, Content::Edit(v) if v.editor.doc.is_dirty());
        if dirty && self.close_armed != Some(i) {
            self.close_armed = Some(i);
            self.message = "unsaved changes: close again to discard them".into();
            return;
        }
        let mut tab = self.tabs.remove(i);
        tab.lsp.shutdown();
        self.message.clear();
        if self.tabs.is_empty() {
            self.push_untitled();
        } else {
            let next = if i < self.active || (i == self.active && i >= self.tabs.len()) { self.active.saturating_sub(1) } else { self.active };
            self.activate(next.min(self.tabs.len() - 1));
        }
        self.close_armed = None;
    }

    fn is_pristine(tab: &Tab) -> bool {
        tab.path.is_none() && matches!(&tab.content, Content::Edit(v) if !v.editor.doc.is_dirty() && v.editor.buffer().len_chars() == 0)
    }

    // ---- content ---------------------------------------------------------------

    /// Mutable access to what the active tab shows.
    pub fn content_mut(&mut self) -> &mut Content {
        &mut self.tabs[self.active].content
    }

    pub fn open_file(&mut self, path: &Path, with_lsp: bool) {
        if let Some(i) = self.tabs.iter().position(|t| t.path.as_deref().is_some_and(|p| same_file(p, path)) && matches!(t.content, Content::Edit(_))) {
            self.activate(i);
            return;
        }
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
        let mut tab = self.make_edit_tab();
        tab.lsp = self.new_glue();
        if let Content::Edit(view) = &mut tab.content {
            view.set_text(&text, lang);
            view.file_name = path.file_name().map_or_else(|| "untitled".into(), |n| n.to_string_lossy().into_owned());
            view.editor.doc.mark_saved();
            if with_lsp {
                tab.lsp.open(view, Some(path), lang);
            }
        }
        tab.path = Some(path.to_path_buf());
        self.message.clear();
        if self.tabs.len() == 1 && Self::is_pristine(&self.tabs[0]) {
            self.tabs[0].lsp.shutdown();
            self.tabs[0] = tab;
            self.activate(0);
        } else {
            self.tabs.push(tab);
            self.activate(self.tabs.len() - 1);
        }
        self.set_size(self.width, self.height);
    }

    pub fn open_diff(&mut self, a: &Path, b: &Path) {
        let (ta, tb) = match (read_text(a), read_text(b)) {
            (Ok(x), Ok(y)) => (x, y),
            (Err(e), _) | (_, Err(e)) => {
                self.message = format!("cannot read files for diff: {e}");
                return;
            }
        };
        let mut v = DiffView::new(&ta, &tb, self.scale, self.width, self.view_height());
        v.set_names(&a.display().to_string(), &b.display().to_string());
        v.set_language(Lang::from_path(b).or_else(|| Lang::from_path(a)));
        v.set_theme(if self.light { Theme::light() } else { Theme::dark() });
        // Ctrl+S in an editable diff writes the right-hand file.
        let tab = Tab { content: Content::Diff(Box::new(v)), path: Some(b.to_path_buf()), lsp: LspGlue::new(self.root.clone()), peek_target: None };
        if self.tabs.len() == 1 && Self::is_pristine(&self.tabs[0]) {
            self.tabs[0] = tab;
            self.activate(0);
        } else {
            self.tabs.push(tab);
            self.activate(self.tabs.len() - 1);
        }
        self.set_size(self.width, self.height);
    }

    pub fn set_light(&mut self, light: bool) {
        self.light = light;
        let theme = if light { Theme::light() } else { Theme::dark() };
        for t in &mut self.tabs {
            match &mut t.content {
                Content::Edit(v) => v.set_theme(theme.clone()),
                Content::Diff(v) => v.set_theme(theme.clone()),
            }
        }
    }

    pub fn set_size(&mut self, w: f32, h: f32) {
        self.width = w;
        self.height = h;
        let vh = self.view_height();
        for t in &mut self.tabs {
            match &mut t.content {
                Content::Edit(v) => v.set_size(w, vh),
                Content::Diff(v) => v.set_size(w, vh),
            }
        }
        self.refresh_bar();
    }

    pub fn set_scale(&mut self, s: f32) {
        self.scale = s;
        for t in &mut self.tabs {
            match &mut t.content {
                Content::Edit(v) => v.set_scale(s),
                Content::Diff(v) => v.set_scale(s),
            }
        }
        self.set_size(self.width, self.height);
    }

    pub fn line_height(&self) -> f32 {
        self.glyphs_ref().metrics().line_height
    }

    pub fn glyphs(&mut self) -> &mut GlyphCache {
        match &mut self.tabs[self.active].content {
            Content::Edit(v) => &mut v.glyphs,
            Content::Diff(v) => &mut v.glyphs,
        }
    }

    pub fn paint(&mut self) -> Frame {
        self.refresh_bar();
        let tab_h = self.tab_h();
        let mut frame = match &mut self.tabs[self.active].content {
            Content::Edit(v) => v.paint(),
            Content::Diff(v) => v.paint(),
        };
        frame.translate_y(tab_h);
        frame.height = self.height.round() as u32;
        let theme = if self.light { Theme::light() } else { Theme::dark() };
        let mut layers = self.bar.paint(self.glyphs_ref(), &theme, self.scale, self.width);
        layers.append(&mut frame.layers);
        frame.layers = layers;
        self.fingerprint = self.look();
        frame
    }

    /// Where the IME candidate window should go: the caret rectangle.
    pub fn caret_rect(&self) -> Option<(f32, f32, f32, f32)> {
        match &self.tabs[self.active].content {
            Content::Edit(v) => {
                let r = v.caret_rect();
                Some((r.x, r.y + self.tab_h(), r.w.max(1.0), r.h))
            }
            Content::Diff(_) => None,
        }
    }

    pub fn title(&self) -> String {
        let tab = &self.tabs[self.active];
        match &tab.content {
            Content::Edit(v) => {
                let dirty = if v.editor.doc.is_dirty() { "● " } else { "" };
                let mut t = format!("{dirty}{} — Kodemill Editor", v.file_name);
                for extra in [tab.lsp.status.as_str(), self.message.as_str()] {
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
        let tab_h = self.tab_h();
        let ev = match ev {
            InputEvent::Key { key, mods } => {
                if self.tab_shortcut(key, mods) {
                    return;
                }
                InputEvent::Key { key, mods }
            }
            InputEvent::MouseDown { x, y, button, mods } if y < tab_h => {
                if button == MouseButton::Left {
                    let hit = self.bar.hit(self.glyphs_ref(), self.scale, x, y);
                    match hit {
                        Some(TabHit::Select(i)) => self.activate(i),
                        Some(TabHit::Close(i)) => self.close_tab(i),
                        None => {}
                    }
                } else if button == MouseButton::Middle {
                    if let Some(TabHit::Select(i) | TabHit::Close(i)) = self.bar.hit(self.glyphs_ref(), self.scale, x, y) {
                        self.close_tab(i);
                    }
                }
                let _ = mods;
                return;
            }
            InputEvent::MouseDown { x, y, button, mods } => InputEvent::MouseDown { x, y: y - tab_h, button, mods },
            InputEvent::MouseUp { x, y, button } => InputEvent::MouseUp { x, y: y - tab_h, button },
            InputEvent::MouseMove { x, y, mods } => {
                self.mouse = (x, y);
                self.bar.mouse = (y < tab_h).then_some((x, y));
                if y < tab_h {
                    return;
                }
                InputEvent::MouseMove { x, y: y - tab_h, mods }
            }
            InputEvent::MouseLeave => {
                self.bar.mouse = None;
                InputEvent::MouseLeave
            }
            InputEvent::Wheel { dx, dy, .. } if self.mouse.1 < tab_h => {
                let (w, s) = (self.width, self.scale);
                let g = match &self.tabs[self.active].content {
                    Content::Edit(v) => &v.glyphs,
                    Content::Diff(v) => &v.glyphs,
                };
                self.bar.wheel(g, s, w, if dx != 0.0 { dx } else { dy });
                return;
            }
            InputEvent::Resize { width, height } => {
                self.set_size(width, height);
                return;
            }
            other => other,
        };
        match &mut self.tabs[self.active].content {
            Content::Edit(v) => {
                v.handle(ev);
            }
            Content::Diff(v) => {
                v.handle(ev);
            }
        }
        self.process_events();
    }

    /// Ctrl+Tab, Ctrl+Shift+Tab, Ctrl+W, Ctrl+N.
    fn tab_shortcut(&mut self, key: Key, mods: Mods) -> bool {
        match (key, mods) {
            (Key::Tab, Mods::CTRL) => self.next_tab(true),
            (Key::Tab, Mods::CTRL_SHIFT) => self.next_tab(false),
            (Key::Char('w'), Mods::CTRL) => self.close_tab(self.active),
            (Key::Char('n'), Mods::CTRL) => self.push_untitled(),
            _ => return false,
        }
        true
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
        let events = match &mut self.tabs[self.active].content {
            Content::Edit(v) => v.drain_events(),
            Content::Diff(v) => v.drain_events(),
        };
        for ev in events {
            match ev {
                ViewEvent::SetClipboard(t) => self.set_clip(t),
                ViewEvent::RequestPaste => {
                    let t = self.get_clip();
                    match &mut self.tabs[self.active].content {
                        Content::Edit(v) => v.paste(&t),
                        Content::Diff(v) => v.paste(&t),
                    }
                }
                ViewEvent::TextChanged => self.tabs[self.active].lsp.text_changed(),
                ViewEvent::Save => self.save(),
                ViewEvent::RequestQuickOpen => self.quick_open(),
                ViewEvent::PickerChosen(i) => self.picker_chosen(i),
                ViewEvent::PeekOpen => {
                    if let Some(loc) = self.tabs[self.active].peek_target.take() {
                        self.goto(&loc.path, loc.range.start);
                    }
                }
                other => {
                    let tab = &mut self.tabs[self.active];
                    if let Content::Edit(v) = &tab.content {
                        tab.lsp.request(v, &other);
                    }
                }
            }
        }
        self.refresh_bar();
    }

    fn picker_chosen(&mut self, i: usize) {
        match self.picker_kind.take() {
            Some(PickerKind::Files) | None => {
                if let Some(rel) = self.quick_files.get(i).cloned() {
                    let p = self.root.join(rel);
                    self.open_file(&p, true);
                }
            }
            Some(PickerKind::References(locs)) => {
                if let Some(l) = locs.get(i) {
                    self.goto(&l.path, l.range.start);
                }
            }
            Some(PickerKind::Actions(actions)) => {
                if let Some(a) = actions.get(i).cloned() {
                    self.run_action(a);
                }
            }
        }
    }

    fn run_action(&mut self, a: CodeAction) {
        if let Some(why) = &a.disabled {
            self.notify(&format!("Not available: {why}"));
        } else if let Some(e) = a.edit {
            self.apply_workspace_edit(e);
        } else if a.resolve_token.is_some() {
            self.tabs[self.active].lsp.resolve(&a);
        } else {
            self.notify("That action needs a server command, which the demo does not run.");
        }
    }

    fn notify(&mut self, text: &str) {
        if let Content::Edit(v) = &mut self.tabs[self.active].content {
            v.notify(text);
        }
    }

    fn save(&mut self) {
        let tab = &mut self.tabs[self.active];
        if let Content::Diff(v) = &tab.content {
            let Some(path) = tab.path.clone().filter(|_| v.is_editable()) else { return };
            match std::fs::write(&path, v.modified_text()) {
                Ok(()) => self.message = format!("saved {}", path.display()),
                Err(e) => self.message = format!("save failed: {e}"),
            }
            return;
        }
        let Content::Edit(view) = &mut tab.content else { return };
        let Some(path) = tab.path.clone() else {
            self.message = "no file name: start the demo with a path to save".into();
            return;
        };
        match std::fs::write(&path, view.editor.text()) {
            Ok(()) => {
                view.editor.doc.mark_saved();
                self.message.clear();
                tab.lsp.saved(view);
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
        self.picker_kind = Some(PickerKind::Files);
        if let Content::Edit(v) = &mut self.tabs[self.active].content {
            v.open_picker("Go to file", items);
        }
    }

    // ---- places -------------------------------------------------------------------

    /// Open `path` (or switch to it) and put the caret at `(line, col)`.
    fn goto(&mut self, path: &Path, pos: (usize, usize)) {
        let abs = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        let open_here = self.tabs[self.active].path.as_deref().is_some_and(|p| same_file(p, &abs));
        if !open_here {
            self.open_file(&abs, true);
        }
        if let Content::Edit(v) = &mut self.tabs[self.active].content {
            let off = v.editor.buffer().position_to_offset(Position { line: pos.0, col: pos.1 });
            v.jump_to(off);
        }
    }

    /// The text of line `line` of `path`, from an open tab if there is one.
    fn line_of(&self, path: &Path, line: usize) -> String {
        for t in &self.tabs {
            if let (Some(p), Content::Edit(v)) = (&t.path, &t.content) {
                if same_file(p, path) {
                    let b = v.editor.buffer();
                    return if line < b.len_lines() { b.line_text(line) } else { String::new() };
                }
            }
        }
        read_text(path).ok().and_then(|t| t.lines().nth(line).map(str::to_string)).unwrap_or_default()
    }

    fn relative(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).display().to_string()
    }

    fn show_references(&mut self, locs: Vec<Location>) {
        let items: Vec<PickerItem> = locs
            .iter()
            .enumerate()
            .map(|(i, l)| PickerItem {
                label: self.line_of(&l.path, l.range.start.0).trim().to_string(),
                detail: format!("{}:{}", self.relative(&l.path), l.range.start.0 + 1),
                data: PickerData::Custom(i),
            })
            .collect();
        let title = format!("{} references", locs.len());
        self.picker_kind = Some(PickerKind::References(locs));
        if let Content::Edit(v) = &mut self.tabs[self.active].content {
            v.open_picker(&title, items);
        }
    }

    fn show_peek(&mut self, loc: Location) {
        let line = loc.range.start.0;
        let first = line.saturating_sub(2);
        let text = {
            let lines: Vec<String> = (first..first + 9).map(|l| self.line_of(&loc.path, l)).collect();
            let mut t = lines.join("\n");
            while t.ends_with('\n') {
                t.pop();
            }
            t
        };
        let title = format!("{}:{}", self.relative(&loc.path), line + 1);
        let lang = Lang::from_path(&loc.path);
        let tab = &mut self.tabs[self.active];
        if let Content::Edit(v) = &mut tab.content {
            v.show_peek(PeekData { title, text, first_line: first, focus: line - first, lang });
            tab.peek_target = Some(loc);
        }
    }

    // ---- workspace edits ----------------------------------------------------------

    /// Apply a server's edits: to open documents in place, to other files on disk.
    pub fn apply_workspace_edit(&mut self, edit: WorkspaceEdit) {
        let (mut files, mut changes) = (0usize, 0usize);
        for fe in &edit.files {
            let slot = self.tabs.iter().position(|t| matches!(t.content, Content::Edit(_)) && t.path.as_deref().is_some_and(|p| same_file(p, &fe.path)));
            let ok = match slot {
                Some(i) => match &mut self.tabs[i].content {
                    Content::Edit(v) => v.apply_text_edits(edits_to_offsets(v, &fe.edits)),
                    Content::Diff(_) => false,
                },
                None => edit_file_on_disk(&fe.path, &fe.edits).is_ok(),
            };
            if ok {
                files += 1;
                changes += fe.edits.len();
            }
        }
        self.message = if edit.files.is_empty() { "nothing to change".into() } else { format!("applied {changes} edit{} in {files} file{}", if changes == 1 { "" } else { "s" }, if files == 1 { "" } else { "s" }) };
        if !edit.resource_ops.is_empty() {
            self.message.push_str(" (file create/rename/delete is not applied by the demo)");
        }
    }

    // ---- time -----------------------------------------------------------------------

    fn look(&self) -> (bool, bool) {
        match &self.tabs[self.active].content {
            Content::Edit(v) => (v.cursor_visible(), v.hover.is_some()),
            Content::Diff(_) => (false, false),
        }
    }

    pub fn tick(&mut self, now: Instant) -> Tick {
        let mut redraw = false;
        let mut wake = false;
        let mut followups = Vec::new();
        let mut jump = None;
        for (i, tab) in self.tabs.iter_mut().enumerate() {
            let Content::Edit(view) = &mut tab.content else { continue };
            let is_active = i == self.active;
            if is_active {
                wake |= view.tick(now);
                redraw |= view.take_repaint();
            }
            tab.lsp.flush(view, false);
            let out = tab.lsp.pump(view);
            if is_active {
                redraw |= out.redraw;
                wake |= tab.lsp.active();
                jump = out.jump;
                followups = out.followups;
            }
        }
        if let Some((path, pos)) = jump {
            self.goto(&path, pos);
            redraw = true;
        }
        for f in followups {
            redraw = true;
            match f {
                Followup::Notice(t) => self.notify(&t),
                Followup::Edit(e) => self.apply_workspace_edit(e),
                Followup::References(l) => self.show_references(l),
                Followup::Peek(l) => self.show_peek(l),
                Followup::Actions(a) => {
                    let items = a
                        .iter()
                        .enumerate()
                        .map(|(i, x)| PickerItem { label: x.title.clone(), detail: if x.is_preferred { "preferred".into() } else { x.kind.clone().unwrap_or_default() }, data: PickerData::Custom(i) })
                        .collect();
                    self.picker_kind = Some(PickerKind::Actions(a));
                    if let Content::Edit(v) = &mut self.tabs[self.active].content {
                        v.open_picker("Quick Fix", items);
                    }
                }
            }
        }
        self.process_events();
        redraw |= self.look() != self.fingerprint;
        Tick { wake_soon: wake, redraw }
    }

    pub fn shutdown(&mut self) {
        for t in &mut self.tabs {
            t.lsp.shutdown();
        }
    }
}

/// Apply char-column edits to a file that is not open.
fn edit_file_on_disk(path: &Path, edits: &[TextEdit]) -> std::io::Result<()> {
    let mut buf = Buffer::new(&read_text(path)?);
    let list: Vec<Edit> = edits
        .iter()
        .map(|(r, t)| {
            let a = buf.position_to_offset(Position { line: r.start.0, col: r.start.1 });
            let b = buf.position_to_offset(Position { line: r.end.0, col: r.end.1 });
            Edit::replace(a, b.max(a), t.clone())
        })
        .collect();
    buf.apply(list).map_err(|e| std::io::Error::other(format!("{e:?}")))?;
    std::fs::write(path, buf.to_string_lossless())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kodemill-session-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn session() -> Session {
        Session::new(900.0, 600.0, 1.0, false)
    }

    #[test]
    fn opening_files_makes_tabs_and_the_first_replaces_the_empty_one() {
        let d = tmp("tabs");
        std::fs::write(d.join("a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(d.join("b.rs"), "fn b() {}\n").unwrap();
        let mut s = session();
        assert_eq!(s.tab_count(), 1);
        s.open_file(&d.join("a.rs"), false);
        assert_eq!(s.tab_count(), 1, "the pristine untitled tab is replaced");
        s.open_file(&d.join("b.rs"), false);
        assert_eq!(s.tab_count(), 2);
        s.open_file(&d.join("a.rs"), false);
        assert_eq!((s.tab_count(), s.active_tab()), (2, 0), "an open file is switched to, not duplicated");
        s.input(InputEvent::Key { key: Key::Tab, mods: Mods::CTRL });
        assert_eq!(s.active_tab(), 1);
        s.input(InputEvent::Key { key: Key::Tab, mods: Mods::CTRL_SHIFT });
        assert_eq!(s.active_tab(), 0);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn closing_a_dirty_tab_needs_confirmation_and_the_last_tab_leaves_an_empty_one() {
        let d = tmp("close");
        std::fs::write(d.join("a.rs"), "x\n").unwrap();
        let mut s = session();
        s.open_file(&d.join("a.rs"), false);
        s.input(InputEvent::Text("edit".into()));
        s.input(InputEvent::Key { key: Key::Char('w'), mods: Mods::CTRL });
        assert!(s.message.contains("unsaved"));
        assert_eq!(s.tab_count(), 1);
        s.input(InputEvent::Key { key: Key::Char('w'), mods: Mods::CTRL });
        assert_eq!(s.tab_count(), 1);
        assert!(matches!(s.content_mut(), Content::Edit(v) if v.editor.buffer().len_chars() == 0));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn clicking_the_tab_bar_switches_and_the_view_sits_below_it() {
        let d = tmp("click");
        std::fs::write(d.join("a.rs"), "a\n").unwrap();
        std::fs::write(d.join("b.rs"), "b\n").unwrap();
        let mut s = session();
        s.open_file(&d.join("a.rs"), false);
        s.open_file(&d.join("b.rs"), false);
        assert_eq!(s.active_tab(), 1);
        s.input(InputEvent::MouseDown { x: 20.0, y: 5.0, button: MouseButton::Left, mods: Mods::NONE });
        assert_eq!(s.active_tab(), 0);
        // a click in the text lands relative to the area below the bar
        let (h, lh) = (s.tab_h(), s.line_height());
        s.input(InputEvent::MouseDown { x: 200.0, y: h + lh * 0.5, button: MouseButton::Left, mods: Mods::NONE });
        if let Content::Edit(v) = s.content_mut() {
            // row 0 ("a"), end of line: offset 1. Without the bar offset this would be row 1.
            assert_eq!(v.editor.selections().primary().head, 1);
        }
        let frame = s.paint();
        assert_eq!(frame.height, 600);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn workspace_edits_hit_open_tabs_and_files_on_disk() {
        use editor_lsp::{FileEdit, TextRange};
        let d = tmp("edit");
        let (a, b) = (d.join("a.rs"), d.join("b.rs"));
        std::fs::write(&a, "let old = 1;\n").unwrap();
        std::fs::write(&b, "use old;\n").unwrap();
        let mut s = session();
        s.open_file(&a, false);
        let e = |l: usize, c0: usize, c1: usize| (TextRange { start: (l, c0), end: (l, c1) }, "new".to_string());
        s.apply_workspace_edit(WorkspaceEdit {
            files: vec![
                FileEdit { path: a.clone(), uri: String::new(), version: None, edits: vec![e(0, 4, 7)] },
                FileEdit { path: b.clone(), uri: String::new(), version: None, edits: vec![e(0, 4, 7)] },
            ],
            resource_ops: vec![],
        });
        assert!(s.message.contains("2 edits in 2 files"), "{}", s.message);
        // the open one changed in memory (and is dirty), the other on disk
        if let Content::Edit(v) = s.content_mut() {
            assert_eq!(v.editor.text(), "let new = 1;\n");
            assert!(v.editor.doc.is_dirty());
        }
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "let old = 1;\n");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "use new;\n");
        let _ = std::fs::remove_dir_all(d);
    }

    // ---- end to end against the mock language server -----------------------------

    fn mock() -> editor_lsp::ServerTemplate {
        editor_lsp::ServerTemplate { command: "python3".into(), args: vec![concat!(env!("CARGO_MANIFEST_DIR"), "/../editor-lsp/tests/mock_server.py").into()], env: vec![] }
    }

    fn pump(s: &mut Session, what: &str, done: impl Fn(&mut Session) -> bool) {
        let start = Instant::now();
        loop {
            s.tick(Instant::now());
            if done(s) {
                return;
            }
            assert!(start.elapsed().as_secs() < 8, "timed out waiting for: {what}");
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
    }

    fn key(s: &mut Session, k: Key, m: Mods) {
        s.input(InputEvent::Key { key: k, mods: m });
    }

    fn view_of(s: &mut Session) -> &mut EditorView {
        match s.content_mut() {
            Content::Edit(v) => v,
            Content::Diff(_) => panic!("diff"),
        }
    }

    /// The whole path with no mock: file opened in a tab -> server from the
    /// tools folder -> diagnostics on screen -> completion after a dot.
    #[test]
    #[ignore = "uses the real servers in the tools folder"]
    fn real_servers_from_the_tools_folder_drive_the_session() {
        fn pump_long(s: &mut Session, what: &str, done: impl Fn(&mut Session) -> bool) {
            let start = Instant::now();
            loop {
                s.tick(Instant::now());
                if done(s) {
                    return;
                }
                assert!(start.elapsed().as_secs() < 90, "timed out waiting for: {what}; title: {}", s.title());
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        // (file, other files, text, typed at the end, expected completion, expected title word)
        let cases: [(&str, &[(&str, &str)], &str, &str, Option<&str>, &str); 6] = [
            ("main.py", &[], "import os\nx: int = \"text\"\n", "os.", Some("getcwd"), "python ready"),
            ("main.go", &[("go.mod", "module smoke\n\ngo 1.21\n")], "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tvar n int = \"text\"\n\t", "fmt.", Some("Println"), "go ready"),
            ("main.ts", &[("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}")], "const n: number = \"text\";\nconst list: number[] = [1];\n", "list.", Some("push"), "typescript ready"),
            ("main.js", &[], "const s = 'abc';\nlet a = ;\n", "s.", Some("toUpperCase"), "javascript ready"),
            ("data.json", &[], "{\n  \"a\": \n}\n", "", None, "json ready"),
            // YAML
            ("config.yml", &[], "key: [1, 2\nother: {\n", "", None, "yaml ready"),
        ];
        for (name, extra, text, typed, want, ready) in cases {
            let d = tmp(&format!("real-{name}"));
            for (f, t) in extra {
                std::fs::write(d.join(f), t).unwrap();
            }
            let doc = d.join(name);
            std::fs::write(&doc, text).unwrap();
            let mut s = session();
            assert!(s.tabs[s.active].lsp.status.is_empty());
            s.open_file(&doc, true);
            pump_long(&mut s, &format!("{name}: server ready"), |s| s.title().contains(ready));
            pump_long(&mut s, &format!("{name}: diagnostics"), |s| !view_of(s).diagnostics.is_empty());
            eprintln!("{name}: {} diagnostic(s), first: {:?}", view_of(&mut s).diagnostics.len(), view_of(&mut s).diagnostics[0].message.lines().next());
            if let Some(want) = want {
                let end = view_of(&mut s).editor.text().len();
                view_of(&mut s).jump_to(end);
                for c in typed.chars() {
                    s.input(InputEvent::Text(c.to_string()));
                }
                pump_long(&mut s, &format!("{name}: completion {want}"), |s| view_of(s).completion.as_ref().is_some_and(|p| p.all.iter().any(|e| e.label.starts_with(want))));
                eprintln!("{name}: completion list offers {want}");
            }
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn language_server_actions_work_end_to_end_against_the_mock() {
        if std::process::Command::new("python3").arg("--version").output().is_err() {
            return;
        }
        let d = tmp("lsp");
        let doc = d.join("doc.rs");
        std::fs::write(&doc, "let old = 1;\nlet x = old;\n").unwrap();
        let mut s = session();
        s.server_override = Some(mock());
        s.open_file(&doc, true);
        assert!(view_of(&mut s).features.rename, "capabilities advertised once the server is attached");

        // references (Shift+F12) -> a picker listing them
        let at = view_of(&mut s).editor.text().find("old;").unwrap();
        view_of(&mut s).jump_to(at);
        key(&mut s, Key::F(12), Mods::SHIFT);
        pump(&mut s, "references picker", |s| view_of(s).picker.as_ref().is_some_and(|p| p.items.len() == 2));
        key(&mut s, Key::Escape, Mods::NONE);

        // peek definition (Alt+F12) -> the panel
        key(&mut s, Key::F(12), Mods::ALT);
        pump(&mut s, "peek", |s| view_of(s).peek.is_some());
        key(&mut s, Key::Escape, Mods::NONE);

        // quick fix (Ctrl+.) -> a picker with the server's actions
        key(&mut s, Key::Char('.'), Mods::CTRL);
        pump(&mut s, "quick fix picker", |s| view_of(s).picker.as_ref().is_some_and(|p| p.items.len() >= 3));
        key(&mut s, Key::Escape, Mods::NONE);

        // go to symbol (Ctrl+Shift+O)
        key(&mut s, Key::Char('o'), Mods::CTRL_SHIFT);
        pump(&mut s, "symbols", |s| view_of(s).picker.as_ref().is_some_and(|p| p.items.len() == 5));
        key(&mut s, Key::Escape, Mods::NONE);

        // format (Shift+Alt+F): the mock replaces the first two chars
        view_of(&mut s).jump_to(0);
        key(&mut s, Key::Char('f'), Mods::ALT_SHIFT);
        pump(&mut s, "format", |s| view_of(s).editor.text().starts_with("fmt tab=4 spaces=True"));

        // rename (F2, type, Enter): the mock edits this document and other.rs
        let at = view_of(&mut s).editor.text().rfind("old").unwrap();
        view_of(&mut s).jump_to(at + 1);
        key(&mut s, Key::F(2), Mods::NONE);
        key(&mut s, Key::Char('a'), Mods::CTRL);
        s.input(InputEvent::Text("fresh".into()));
        key(&mut s, Key::Enter, Mods::NONE);
        pump(&mut s, "rename applied", |s| view_of(s).editor.text().contains("fresh"));
        assert!(s.message.contains("edit"), "{}", s.message);
        s.shutdown();
        let _ = std::fs::remove_dir_all(d);
    }
}
