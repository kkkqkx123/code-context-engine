//! Relation canvas built on the `compograph` library set.

mod canvas;
pub mod model;

pub use canvas::{CanvasEvent, GraphCanvas};
pub use model::{LayoutKind, Topology};
