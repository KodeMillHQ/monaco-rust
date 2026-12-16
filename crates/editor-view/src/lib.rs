//! Editor widget: display list, glyphs, software rasterizer, theme, folding
//! and (in later modules) the editor view itself.

pub mod fold;
pub mod frame;
pub mod glyphs;
pub mod raster;
pub mod theme;

pub use frame::{Color, Frame, GlyphStyle, Item, Layer, Rect};
pub use glyphs::{BitmapKind, FontMetrics, GlyphBitmap, GlyphCache};
pub use theme::Theme;
