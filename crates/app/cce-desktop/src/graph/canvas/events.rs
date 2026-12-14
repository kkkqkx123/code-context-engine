//! Canvas events.


/// The canvas never talks to the client or the navigator: it reports what the
/// user asked for and the panel decides, so the widget stays reusable and
/// testable without a backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanvasEvent {
    /// A node was double clicked: re-root the neighbourhood on it.
    Expand { label: String },
}
