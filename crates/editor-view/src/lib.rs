//! Editor widget: display list, glyphs, software rasterizer, theme, folding
//! and (in later modules) the editor view itself.

pub mod bidi;
pub mod brackets;
pub mod diffview;
pub mod fold;
pub mod frame;
pub mod glyphs;
pub mod input;
pub mod knowledge;
pub mod raster;
pub mod scopes;
pub mod snippet;
pub mod paint;
pub mod tabs;
pub mod theme;
pub mod view;
pub mod wrap;
pub mod widgets;

pub use frame::{Color, Frame, GlyphStyle, Item, Layer, Rect};
pub use glyphs::{BitmapKind, FontMetrics, GlyphBitmap, GlyphCache};
pub use theme::Theme;
pub use input::{Action, InputEvent, Key, Mods, MouseButton};
pub use view::{EditorView, Geometry, LanguageFeatures, ViewEvent, ViewOptions};
pub use snippet::Snippet;
pub use widgets::{CompletionEntry, ContextMenu, MenuCmd, MenuItem, PeekData, PickerData, PickerItem, LineMark, LineMarkKind, Severity, SignatureInfoView, ViewDiagnostic, ViewSymbol};
pub use diffview::{DiffMode, DiffView};
pub use tabs::{TabBar, TabHit, TabInfo};
pub use paint::{Canvas, fit, text_cells};
