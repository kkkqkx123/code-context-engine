//! Layout kinds.

use super::topology::*;

use compograph_graph::{AdjacencySnapshot, FixedNodes, NodeIndex, Positions};
use compograph_layout::{
    BreadthFirstLayout, BreadthFirstOptions, ForceLayout, ForceOptions, GridLayout, LayoutEngine,
    RadialLayout,
};
use compograph_types::Point2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutKind {
    /// Force-directed: shows clusters and hubs, the useful default for code
    /// graphs where fan-in and fan-out are the question.
    #[default]
    Force,
    /// Concentric rings by degree: reads like a dependency depth chart.
    Radial,
    /// Layered by graph distance: reads like a call chain flowing downward.
    Hierarchy,
    /// Regular grid: the only deterministic ordering when nothing else reads.
    Grid,
}

impl LayoutKind {
    /// Every layout, in display order.
    pub const ALL: [Self; 4] = [Self::Force, Self::Hierarchy, Self::Radial, Self::Grid];

    /// Catalogue key for the layout name.
    pub fn key(self) -> &'static str {
        match self {
            Self::Force => "graph.layout.force",
            Self::Hierarchy => "graph.layout.hierarchy",
            Self::Radial => "graph.layout.radial",
            Self::Grid => "graph.layout.grid",
        }
    }

    /// Runs the layout over the whole topology.
    ///
    /// `previous` seeds the run so a dragged arrangement survives a layout
    /// switch instead of snapping back; `fixed` pins the dragged nodes while
    /// their surroundings settle. Force shortens its synchronous run on
    /// large answers so the first frame stays responsive.
    pub fn compute(
        self,
        topology: &Topology,
        previous: &Positions,
        fixed: &FixedNodes,
    ) -> Positions {
        let ids = topology.ids();
        let snapshot = AdjacencySnapshot::from_parts(ids.clone(), topology.pairs());
        // A fresh answer has no history to seed from; the spiral keeps the
        // first force frame spread instead of stacked at the origin.
        let seeded;
        let previous = if previous.is_empty() && !ids.is_empty() && matches!(self, Self::Force) {
            seeded = spiral_seed(&ids);
            &seeded
        } else {
            previous
        };
        match self {
            Self::Force => {
                let count = topology.nodes.len();
                let iterations = if count <= 300 {
                    500
                } else if count <= 800 {
                    200
                } else {
                    80
                };
                ForceLayout::with_options(ForceOptions {
                    iterations,
                    ..ForceOptions::default()
                })
                .layout(&snapshot, previous, fixed)
            }
            Self::Radial => RadialLayout::new(Point2::ZERO).layout(&snapshot, previous, fixed),
            Self::Hierarchy => {
                let side = (topology.nodes.len() as f32).sqrt().ceil().max(1.0);
                let extent = side * 120.0;
                BreadthFirstLayout::with_options(BreadthFirstOptions {
                    center: Point2::ZERO,
                    width: extent,
                    height: extent,
                    directed: true,
                    ..BreadthFirstOptions::default()
                })
                .layout(&snapshot, previous, fixed)
            }
            Self::Grid => {
                let side = (topology.nodes.len() as f32).sqrt().ceil().max(1.0);
                let extent = side * 120.0;
                GridLayout::new(Point2::ZERO, extent, extent).layout(&snapshot, previous, fixed)
            }
        }
    }
}

/// Golden-angle spiral seed for a fresh force run.
///
/// Spreading nodes before physics keeps overlap tests from starting at
/// near-zero distance, so the first frame never stacks all nodes at the
/// origin. The layout still settles the same neighbourhoods afterwards.
pub fn spiral_seed(ids: &[NodeIndex]) -> Positions {
    let mut seeded = Positions::with_capacity(ids.len());
    for (position, id) in ids.iter().enumerate() {
        let radius = 30.0 * (position as f32).sqrt();
        let angle = position as f32 * 2.4;
        seeded.insert(*id, Point2::new(radius * angle.cos(), radius * angle.sin()));
    }
    seeded
}

/// True when dragged pins survive a switch to `kind`.
///
/// Radial and grid placements are deterministic by construction, so a pin
/// would silently break their geometry; switching there clears the pins.
/// Hierarchy keeps pins: the engine holds fixed nodes at their position.
pub fn pins_survive_layout(kind: LayoutKind) -> bool {
    matches!(kind, LayoutKind::Force | LayoutKind::Hierarchy)
}

/// Half extent of a node body in world units, matching the paint plan.
pub const NODE_HALF_EXTENT: f32 = 12.0;

/// Tolerance in world units applied on top of the body when picking.
pub const PICK_TOLERANCE: f32 = 6.0;
