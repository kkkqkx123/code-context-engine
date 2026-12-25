//! Camera helpers.

use super::layout::*;
use super::topology::*;

use compograph_graph::{NodeIndex, Positions};
use compograph_types::Point2;

pub fn hit_test(topology: &Topology, positions: &Positions, world: Point2) -> Option<usize> {
    let mut best: Option<(usize, f32)> = None;
    for index in 0..topology.nodes.len() {
        let Some(center) = positions.get(&NodeIndex::new(index)).copied() else {
            continue;
        };
        let dx = center.x - world.x;
        let dy = center.y - world.y;
        if dx.abs() > NODE_HALF_EXTENT + PICK_TOLERANCE
            || dy.abs() > NODE_HALF_EXTENT + PICK_TOLERANCE
        {
            continue;
        }
        let distance = dx * dx + dy * dy;
        if best.is_none_or(|(_, current)| distance < current) {
            best = Some((index, distance));
        }
    }
    best.map(|(index, _)| index)
}

/// Frames every node inside the viewport, keeping a fixed margin.
///
/// An empty position set leaves the camera untouched so clearing an answer
/// never collapses the view to the origin.
pub fn fit_camera(
    camera: &mut compograph_render::Camera,
    positions: &Positions,
    viewport: compograph_types::Vec2,
    padding: f32,
) -> bool {
    let Some(bounds) = compograph_render::graph_bounds(positions, 0.0) else {
        return false;
    };
    camera.fit_to_bounds(bounds, viewport, padding);
    true
}
