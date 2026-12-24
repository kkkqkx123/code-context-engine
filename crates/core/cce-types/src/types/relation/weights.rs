//! Structural edge weights shared by graph analysis and traversal.
//!
//! The same relation between the same endpoints must weigh the same no
//! matter which layer computes it, so community weighting, weighted degree
//! precomputation and traversal all funnel through these helpers.

use super::classification::RelationType;

/// Structural strength intrinsic to a relation type.
///
/// This is how firmly one entity leans on another, not how believable the link
/// is: a direct call anchors the caller on its target (1.0), a method call
/// slightly less (0.9), field access is moderate (0.5) and a bare type reference
/// is the lightest link (0.3). Confidence is a separate axis carried on the
/// edge itself.
pub fn edge_weight(relation_type: &RelationType) -> f32 {
    use RelationType::*;
    match relation_type {
        DirectCall => 1.0,
        InstanceMethodCall | StaticMethodCall | ChainedMethodCall => 0.9,
        ConstructorCall | PointerCall | CallbackCall | GenericCall | MacroCall => 0.8,
        GoroutineCall | DeferredCall | AsyncCall | HigherOrderCall => 0.7,
        FieldAccess => 0.5,
        TypeReference => 0.3,
        _ => 0.6,
    }
}

/// Hotness multiplier derived from how many call sites a caller uses to reach
/// the target.
///
/// Logarithmic in the frequency so a heavily repeated edge outranks a
/// single-site one without letting one hub swamp every weighted traversal:
/// each doubling of the call-site count adds one to the factor. A frequency of
/// one leaves the type weight untouched, so edges with no repetition carry
/// exactly the weight their relation type assigns.
pub fn call_frequency_weight(call_frequency: u64) -> f32 {
    if call_frequency <= 1 {
        return 1.0;
    }
    1.0 + call_frequency.max(2).ilog2() as f32
}

/// Bearing of an edge: its structural strength scaled by call heat.
///
/// Every edge construction path funnels through here so the same relation
/// between the same endpoints weighs the same regardless of how it was reached.
/// A `call_frequency` of zero (a traversal step that records no per-site tally)
/// leaves the type weight untouched.
pub fn edge_load(relation_type: &RelationType, call_frequency: u64) -> f32 {
    edge_weight(relation_type) * call_frequency_weight(call_frequency)
}
