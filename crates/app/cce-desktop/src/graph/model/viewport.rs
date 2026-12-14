//! Viewport helpers.

use super::*;
use super::layout::*;

use compograph_graph::Positions;
use compograph_render::graph_bounds;
use compograph_types::{Point2, Rect, Vec2};

pub fn should_refine_background(count: usize, kind: LayoutKind) -> bool {
    matches!(kind, LayoutKind::Force) && count > BACKGROUND_REFINE_THRESHOLD
}

/// Panel rectangle of the minimap overview inside a viewport.
pub fn minimap_panel_rect(viewport: Vec2) -> Rect {
    Rect::new(
        Point2::new(
            (viewport.x - MINIMAP_WIDTH - MINIMAP_MARGIN).max(0.0),
            (viewport.y - MINIMAP_HEIGHT - MINIMAP_MARGIN).max(0.0),
        ),
        Vec2::new(MINIMAP_WIDTH, MINIMAP_HEIGHT),
    )
}

/// Model-space point under a minimap panel point, inverting the painter map.
///
/// The forward map (`build_minimap`) projects model space into the panel
/// through the graph bounds, so the inverse reuses the same scale and base.
/// An empty position set has no mapping and yields nothing.
pub fn minimap_world_at(
    point: Point2,
    panel: Rect,
    positions: &Positions,
    node_side: f32,
    pad: f32,
) -> Option<Point2> {
    if positions.is_empty() {
        return None;
    }
    let graph =
        graph_bounds(positions, pad).unwrap_or(Rect::new(Point2::ZERO, Vec2::new(1.0, 1.0)));
    if graph.size.x <= 0.0 || graph.size.y <= 0.0 {
        return None;
    }
    let mut scale = (panel.size.x / graph.size.x).min(panel.size.y / graph.size.y);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let thumb = (node_side * scale).max(1.0);
    let usable = Vec2::new(
        (panel.size.x - thumb).max(1.0),
        (panel.size.y - thumb).max(1.0),
    );
    scale = (usable.x / graph.size.x).min(usable.y / graph.size.y);
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let used = Vec2::new(graph.size.x * scale, graph.size.y * scale);
    let base = Point2::new(
        panel.origin.x + (panel.size.x - used.x) * 0.5,
        panel.origin.y + (panel.size.y - used.y) * 0.5,
    );
    // Panel margins map outside the graph; clamping keeps a click on the
    // empty rim from throwing the viewport onto empty space.
    let world = Point2::new(
        graph.origin.x + (point.x - base.x) / scale,
        graph.origin.y + (point.y - base.y) / scale,
    );
    Some(Point2::new(
        world.x.clamp(graph.origin.x, graph.origin.x + graph.size.x),
        world.y.clamp(graph.origin.y, graph.origin.y + graph.size.y),
    ))
}

/// Maximum community rows shown in the panel legend; the remainder folds
/// into a trailing count so a fragmented partition cannot explode the panel.
pub const LEGEND_MAX_COMMUNITIES: usize = 6;

/// Minimum members for a community to paint.
///
/// Singleton communities carry no grouping information; giving each a
/// saturated fill turns the canvas into confetti, so they fall back to the
/// type palette while real communities keep their colour, box and legend row.
pub const MIN_COMMUNITY_SIZE: usize = 2;

/// Clamps a raw ceiling into the supported range so a stray settings value
/// or a pasted input can never collapse the picture or stall layout.
pub fn clamp_limit(raw: usize) -> usize {
    raw.clamp(MIN_GRAPH_NODES, MAX_GRAPH_NODES)
}
