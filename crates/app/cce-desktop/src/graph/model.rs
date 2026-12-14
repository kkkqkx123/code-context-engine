//! Canvas-side topology: the payload of one graph answer, indexed for drawing.
//!
//! The desktop canvas consumes answers that already carry nodes and edges
//! (neighbourhood, path, explicit subgraph). Everything here is pure data so
//! it can be unit tested without a window: the paint layer only reads it.


/// Default node ceiling for one canvas.
///
/// The graph panel's `limit` input usually stays at 200; the ceiling keeps a
/// pasted larger limit from turning a quick look into thousands of layouts.
pub const DEFAULT_MAX_NODES: usize = 200;

/// Hard bounds for the configurable node ceiling.
///
/// The lower bound keeps a fitted picture readable; the upper bound lines up
/// with the background layout driver, beyond which a synchronous first frame
/// would block the interface thread.
pub const MIN_GRAPH_NODES: usize = 50;
/// Largest answer the canvas lays out synchronously.
pub const MAX_GRAPH_NODES: usize = 2000;

/// Node count above which the minimap appears even on a fitted view.
///
/// Fitted answers at the default ceiling stay minimap-free; larger answers
/// gain the overview regardless of zoom.
pub const MINIMAP_NODE_THRESHOLD: usize = 300;

/// Minimap footprint in the bottom-right corner, in logical pixels.
pub const MINIMAP_WIDTH: f32 = 140.0;
pub const MINIMAP_HEIGHT: f32 = 100.0;
/// Margin between the minimap panel and the canvas edges.
pub const MINIMAP_MARGIN: f32 = 12.0;
/// Model-space padding around the graph bounds shared by the forward and
/// inverse minimap mapping, matching the painter call.
pub const MINIMAP_PAD: f32 = 4.0;
/// Model-space extent of a node body used for minimap thumbnails.
pub const MINIMAP_NODE_SIDE: f32 = NODE_HALF_EXTENT * 2.0;

/// Node count above which force layouts refine in the background.
///
/// The synchronous first frame stays responsive up to this size; larger
/// answers paint the fast tiers first and converge through write-backs.
pub const BACKGROUND_REFINE_THRESHOLD: usize = 300;
/// Starting temperature of a background refinement run.
///
/// The synchronous first frame already cooled from the default start, so a
/// fresh background simulation restarting there would scatter the settled
/// arrangement before converging again. Starting near-settled keeps the
/// refinement converging instead of jumping; physics otherwise match.
pub const BACKGROUND_INITIAL_TEMP: f32 = 16.0;
/// Force iterations per background chunk between write-backs.
pub const BACKGROUND_CHUNK_ITERATIONS: usize = 25;
/// Upper bound on background chunks per answer, stopping runaway refinement.
pub const BACKGROUND_MAX_CHUNKS: usize = 16;

/// True when a force answer is large enough to refine off the UI thread.
///
/// Radial and grid placements are single-pass by construction, so only
/// force-directed runs pay for background convergence.

mod camera;
mod community;
mod layout;
mod style;
mod topology;
mod viewport;

#[cfg(test)]
mod tests;

pub use layout::{
    LayoutKind, NODE_HALF_EXTENT, pins_survive_layout,
};
pub use style::{
    confidence_style, domain_arrow, domain_dash, domain_tint, domain_visible,
    edge_attenuation, in_highlight_set, kind_short_name, matches_search, node_shape, weight_width,
};
pub use topology::{CanvasNode, Topology};
pub use camera::{fit_camera, hit_test};
pub use community::minimap_visible;
pub use viewport::{
    LEGEND_MAX_COMMUNITIES, MIN_COMMUNITY_SIZE, clamp_limit, minimap_panel_rect,
    minimap_world_at, should_refine_background,
};
pub use style::DOMAIN_ORDER;
