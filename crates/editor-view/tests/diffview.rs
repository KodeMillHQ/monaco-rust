use editor_syntax::Lang;
use editor_view::raster;
use editor_view::{DiffMode, DiffView, InputEvent, Key, Mods, MouseButton};
use std::path::PathBuf;

const A: &str = r#"use std::collections::HashMap;

pub struct Inventory {
    items: HashMap<String, u32>,
}

impl Inventory {
    pub fn new() -> Self {
        Self { items: HashMap::new() }
    }

    pub fn add(&mut self, name: &str, count: u32) {
        *self.items.entry(name.to_string()).or_insert(0) += count;
    }

    pub fn total(&self) -> u32 {
        self.items.values().sum()
    }
}

fn helper_one() {}
fn helper_two() {}
fn helper_three() {}
fn helper_four() {}
fn helper_five() {}
fn helper_six() {}
fn helper_seven() {}
fn helper_eight() {}

fn main() {
    let mut inv = Inventory::new();
    inv.add("apple", 3);
    println!("total = {}", inv.total());
}
"#;

const B: &str = r#"use std::collections::BTreeMap;

pub struct Inventory {
    items: BTreeMap<String, u32>,
}

impl Inventory {
    pub fn new() -> Self {
        Self { items: BTreeMap::new() }
    }

    /// Add `count` of `name`.
    pub fn add(&mut self, name: &str, count: u32) {
        *self.items.entry(name.to_string()).or_insert(0) += count;
    }

    pub fn total(&self) -> u32 {
        self.items.values().sum()
    }
}

fn helper_one() {}
fn helper_two() {}
fn helper_three() {}
fn helper_four() {}
fn helper_five() {}
fn helper_six() {}
fn helper_seven() {}
fn helper_eight() {}

fn main() {
    let mut inv = Inventory::new();
    inv.add("apple", 3);
    inv.add("pear", 4);
    println!("total = {}", inv.total());
}
"#;

fn view() -> DiffView {
    let mut v = DiffView::new(A, B, 1.0, 1100.0, 560.0);
    v.set_language(Some(Lang::Rust));
    v.set_names("inventory.rs (HEAD)", "inventory.rs (working tree)");
    v
}

fn shot(v: &mut DiffView, name: &str) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    let frame = v.paint();
    raster::render(&frame, &mut v.glyphs).save_png(&dir.join(format!("{name}.png"))).unwrap();
}

#[test]
fn finds_all_five_changes() {
    let v = view();
    assert_eq!(v.hunk_count(), 5, "import, field type, constructor, doc comment, new call");
}

#[test]
fn side_by_side_and_inline_render() {
    let mut v = view();
    shot(&mut v, "20-diff-side-by-side");
    v.set_mode(DiffMode::Inline);
    shot(&mut v, "21-diff-inline");
}

#[test]
fn identical_texts_have_no_changes() {
    let mut v = DiffView::new("a\nb\n", "a\nb\n", 1.0, 800.0, 400.0);
    assert_eq!(v.hunk_count(), 0);
    v.next_change();
    assert_eq!(v.current_hunk(), None);
    shot(&mut v, "22-diff-identical");
}

#[test]
fn f7_walks_the_changes_and_wraps() {
    let mut v = view();
    let n = v.hunk_count();
    for i in 0..n {
        v.handle(InputEvent::Key { key: Key::F(7), mods: Mods::NONE });
        assert_eq!(v.current_hunk(), Some(i));
    }
    v.handle(InputEvent::Key { key: Key::F(7), mods: Mods::NONE });
    assert_eq!(v.current_hunk(), Some(0));
    v.handle(InputEvent::Key { key: Key::F(7), mods: Mods::SHIFT });
    assert_eq!(v.current_hunk(), Some(n - 1));
}

#[test]
fn collapsing_hides_unchanged_runs_and_click_expands() {
    let mut v = view();
    let full = v.row_count();
    v.set_collapse_unchanged(true);
    assert!(v.row_count() < full, "{} vs {full}", v.row_count());
    shot(&mut v, "23-diff-collapsed");
    // click the first folded row to expand it
    let before = v.row_count();
    let mut expanded = false;
    for row in 0..before {
        let y = 24.0 * 1.6 + row as f32 * 20.0 + 5.0;
        v.handle(InputEvent::MouseDown { x: 300.0, y, button: MouseButton::Left, mods: Mods::NONE });
        if v.row_count() > before {
            expanded = true;
            break;
        }
    }
    assert!(expanded, "clicking a folded row should expand it");
    v.set_collapse_unchanged(false);
    assert_eq!(v.row_count(), full);
}

#[test]
fn side_by_side_rows_are_aligned() {
    // An added line leaves a filler row on the left; both panes have the same row count.
    let v = DiffView::new("a\nc\n", "a\nb\nc\n", 1.0, 800.0, 400.0);
    assert_eq!(v.row_count(), 3, "a, the added b (with a filler on the left), c");
}

#[test]
fn scrolling_is_clamped_and_synchronised() {
    let big_a: String = (0..300).map(|i| format!("line {i}\n")).collect();
    let big_b: String = (0..300).map(|i| if i == 150 { "changed\n".to_string() } else { format!("line {i}\n") }).collect();
    let mut v = DiffView::new(&big_a, &big_b, 1.0, 900.0, 500.0);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: 1.0e9, mods: Mods::NONE });
    assert!(v.scroll_y() > 0.0 && v.scroll_y() <= 301.0 * 20.0);
    v.handle(InputEvent::Wheel { dx: 0.0, dy: -1.0e9, mods: Mods::NONE });
    assert_eq!(v.scroll_y(), 0.0);
    v.next_change();
    assert!(v.scroll_y() > 1000.0, "scrolled to the change at line 150: {}", v.scroll_y());
    shot(&mut v, "24-diff-scrolled");
}

#[test]
fn header_buttons_switch_mode() {
    let mut v = view();
    // The header is the first row of pixels; hit the "Inline" button by scanning.
    let mut hit = false;
    for x in (0..1100).step_by(4) {
        v.handle(InputEvent::MouseDown { x: x as f32, y: 14.0, button: MouseButton::Left, mods: Mods::NONE });
        if v.mode() == DiffMode::Inline {
            hit = true;
            break;
        }
    }
    assert!(hit);
}

#[test]
fn ignoring_whitespace_removes_whitespace_only_changes() {
    let mut v = DiffView::new("fn a() {}\n", "fn a() {}   \n", 1.0, 800.0, 400.0);
    assert_eq!(v.hunk_count(), 1);
    v.set_ignore_trim_whitespace(true);
    assert_eq!(v.hunk_count(), 0);
}
