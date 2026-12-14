//! Node palette lookups.

use super::*;


/// Neutral fills used when a node kind is not in the palette.
pub(crate) const DEFAULT_FILL: u32 = 0xf1f5f9;
pub(crate) const DEFAULT_STROKE: u32 = 0x94a3b8;
pub(crate) const IMPACT_STROKE: u32 = 0x2563eb;

/// Fill and border of a node kind, read from the shared node palette.
///
/// The slot comes from the shared short-name mapping so the palette and the
/// future subtitle never disagree; an unknown kind keeps neutral fills.
pub(crate) fn palette(kind: &str) -> (u32, u32) {
    let slot = match model::kind_short_name(kind) {
        "callable" => ("--node-callable-bg", "--node-callable-border"),
        "contract" => ("--node-contract-bg", "--node-contract-border"),
        "type" => ("--node-type-bg", "--node-type-border"),
        "value" => ("--node-value-bg", "--node-value-border"),
        "container" => ("--node-container-bg", "--node-container-border"),
        _ => return (DEFAULT_FILL, DEFAULT_STROKE),
    };
    (packed(slot.0, DEFAULT_FILL), packed(slot.1, DEFAULT_STROKE))
}

/// Packed `0xRRGGBB` value of a node palette token.
pub(crate) fn packed(name: &str, fallback: u32) -> u32 {
    design_tokens::packed(Section::Nodes, name).unwrap_or(fallback)
}
