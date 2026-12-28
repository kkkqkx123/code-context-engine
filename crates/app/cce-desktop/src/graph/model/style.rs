//! Node and edge styling.

use compograph_render::{ArrowKind, NodeShape};

use crate::{design_tokens, design_tokens::Section};

/// Resolve a graph opacity factor from the shared token catalogue.
fn graph_factor(name: &str, fallback: f32) -> f32 {
    design_tokens::factor(Section::Graph, name).unwrap_or(fallback)
}

pub fn kind_short_name(kind: &str) -> &'static str {
    let kind = kind.to_ascii_lowercase();
    if kind.contains("func") || kind.contains("method") || kind.contains("call") {
        "callable"
    } else if kind.contains("trait") || kind.contains("interface") || kind.contains("contract") {
        "contract"
    } else if kind.contains("type")
        || kind.contains("class")
        || kind.contains("struct")
        || kind.contains("enum")
        || kind.contains("union")
    {
        "type"
    } else if kind.contains("const")
        || kind.contains("field")
        || kind.contains("var")
        || kind.contains("value")
        || kind.contains("property")
    {
        "value"
    } else if kind.contains("module")
        || kind.contains("file")
        || kind.contains("package")
        || kind.contains("namespace")
    {
        "container"
    } else {
        "node"
    }
}

/// Weight multiplier of an edge confidence, discounting weak evidence.
///
/// Explicitly extracted relations count fully; inferred and heuristic
/// links contribute half so they cannot glue unrelated clusters together.
pub fn confidence_discount(confidence: &str) -> f32 {
    if confidence.eq_ignore_ascii_case("extracted") {
        1.0
    } else {
        0.5
    }
}

/// Opacity factor and line width for an edge confidence.
///
/// Extracted relations stay fully opaque at the regular width; weaker evidence
/// fades by the same shared tokens the web canvas uses. Selection dimming
/// multiplies on top of the factor.
pub fn confidence_style(confidence: &str) -> (f32, f32) {
    let opacity = if confidence.eq_ignore_ascii_case("extracted") {
        1.0
    } else if confidence.eq_ignore_ascii_case("inferred") {
        graph_factor("--graph-confidence-inferred", 0.55)
    } else if confidence.eq_ignore_ascii_case("heuristic") {
        graph_factor("--graph-confidence-heuristic", 0.6)
    } else {
        graph_factor("--graph-confidence-unknown", 0.75)
    };
    // Width follows the same evidence factor so opacity and thickness never
    // contradict each other on a single edge.
    (opacity, 0.8 + 0.4 * opacity)
}

/// Relation domains in display order, shared with the web canvas.
///
/// The backend sends the authoritative domain per edge; the inference below
/// only covers payloads that omit it.
pub const DOMAIN_ORDER: [&str; 6] = [
    "call",
    "dependency",
    "structural",
    "reference",
    "template",
    "other",
];

/// Normalizes a raw domain string to the shared vocabulary.
pub fn normalize_domain(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "call" => "call",
        "dependency" => "dependency",
        "structural" => "structural",
        "reference" => "reference",
        "template" => "template",
        _ => "other",
    }
}

/// Infers a domain from the relation string for payloads without one.
pub(crate) fn infer_domain_from_relation(relation: &str) -> &'static str {
    let value = relation.trim();
    if value.starts_with("call.") {
        return "call";
    }
    if value.starts_with("dependency.") {
        return "dependency";
    }
    match value {
        "inheritance"
        | "implementation"
        | "trait_bound"
        | "trait_inheritance"
        | "protocol_implementation"
        | "contains"
        | "impl_association"
        | "embedding"
        | "mixin" => "structural",
        "contains.element" | "reference.template" | "parameter.binding" | "callback.event" => {
            "template"
        }
        "type_reference" | "field_access" => "reference",
        _ => "other",
    }
}

/// Resolves an edge domain, trusting the backend field first.
pub fn edge_domain(domain: &str, relation: &str) -> &'static str {
    if !domain.trim().is_empty() && normalize_domain(domain) != "other" {
        return normalize_domain(domain);
    }
    if domain.trim().eq_ignore_ascii_case("other") {
        return "other";
    }
    infer_domain_from_relation(relation)
}

/// Stroke colour of a domain, read from the shared graph token palette.
pub fn domain_tint(domain: &str, relation: &str) -> u32 {
    let name = match edge_domain(domain, relation) {
        "call" => "--graph-domain-call",
        "dependency" => "--graph-domain-dependency",
        "structural" => "--graph-domain-structural",
        "reference" => "--graph-domain-reference",
        "template" => "--graph-domain-template",
        _ => "--graph-domain-other",
    };
    design_tokens::packed(Section::Graph, name).unwrap_or(0xbe_123c)
}

/// Dash pattern of a domain for solid-confidence edges.
///
/// Confidence dashing wins when the evidence is weak; this only textures
/// fully extracted edges so dependency and reference links keep reading.
pub fn domain_dash(domain: &str, relation: &str) -> Option<(f32, f32)> {
    match edge_domain(domain, relation) {
        "dependency" => Some((6.0, 4.0)),
        "reference" => Some((2.0, 3.0)),
        _ => None,
    }
}

/// Arrowhead of a domain; template uses a dot, other a vee, rest a triangle.
pub fn domain_arrow(domain: &str, relation: &str) -> ArrowKind {
    match edge_domain(domain, relation) {
        "template" => ArrowKind::Dot,
        "other" => ArrowKind::Vee,
        _ => ArrowKind::Triangle,
    }
}

/// Line width from the structural bearing, shared with the web mapping.
///
/// The backend scales the relation strength by call-site fan-in; a missing
/// or out-of-range weight clamps to the same span the web canvas uses.
pub fn weight_width(weight: f32) -> f32 {
    pub(crate) const MIN_WEIGHT: f32 = 0.3;
    pub(crate) const MAX_WEIGHT: f32 = 4.0;
    pub(crate) const MIN_WIDTH: f32 = 1.0;
    pub(crate) const MAX_WIDTH: f32 = 4.5;
    if !weight.is_finite() {
        return 1.0;
    }
    let clamped = weight.clamp(MIN_WEIGHT, MAX_WEIGHT);
    MIN_WIDTH + (clamped - MIN_WEIGHT) / (MAX_WEIGHT - MIN_WEIGHT) * (MAX_WIDTH - MIN_WIDTH)
}

/// Extra opacity factor for conditional and external edges.
///
/// A guarded edge only exists under its predicate, so it fades; an edge
/// leaving the project fades on its own axis, independent of confidence.
pub fn edge_attenuation(_confidence: &str, is_external: bool, has_cfg: bool) -> f32 {
    let mut factor = 1.0;
    if has_cfg {
        factor *= graph_factor("--graph-condition-opacity", 0.45);
    }
    if is_external {
        factor *= 0.6;
    }
    factor
}

/// Body shape of an entity kind, shared with the web silhouette vocabulary.
///
/// External entities keep the diamond; unclassified ones the pentagon so
/// they never share a silhouette with a classified value.
pub fn node_shape(kind: &str) -> NodeShape {
    if kind.eq_ignore_ascii_case("external") {
        return NodeShape::Diamond;
    }
    match kind_short_name(kind) {
        "callable" => NodeShape::RoundedRect,
        "type" => NodeShape::Square,
        "contract" => NodeShape::Hexagon,
        "value" => NodeShape::Ellipse,
        "container" => NodeShape::Octagon,
        _ => NodeShape::Pentagon,
    }
}

/// True when a label passes the canvas search.
///
/// Short needles disable filtering so typing never blanks the picture.
pub fn matches_search(label: &str, needle: &str) -> bool {
    let needle = needle.trim();
    if needle.len() < 2 {
        return true;
    }
    label
        .to_ascii_lowercase()
        .contains(&needle.to_ascii_lowercase())
}

/// True when an edge domain stays visible under the active filter.
pub fn domain_visible(domain: &str, relation: &str, visible: &[String]) -> bool {
    let resolved = edge_domain(domain, relation);
    visible
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case(resolved))
}

/// True when a node id or label belongs to a highlight set.
pub fn in_highlight_set(id: &str, label: &str, set: &[String]) -> bool {
    set.iter().any(|entry| entry == id || entry == label)
}
