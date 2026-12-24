//! Edge weights.

use cce_types::Span;

pub use cce_types::relation::{call_frequency_weight, edge_load, edge_weight};

pub(crate) fn location_of(span: &Span) -> String {
    if span.start_position.row == usize::MAX {
        String::new()
    } else {
        format!("L{}", span.start_position.row + 1)
    }
}
