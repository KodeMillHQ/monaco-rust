//! Renderer-agnostic text editing engine.
//!
//! No windowing, GPU, filesystem or async code lives here, so every editing
//! behaviour can be tested headless. Offsets everywhere are char offsets.

pub mod buffer;
pub mod document;
pub mod edit;
pub mod selection;

pub use buffer::{Applied, Buffer, ByteEdit, Eol, Point, Position};
pub use document::{ChangeRecord, Document, EditKind};
pub use edit::{Assoc, Edit, EditError, map_offset, normalize};
pub use selection::{Selection, SelectionSet};
