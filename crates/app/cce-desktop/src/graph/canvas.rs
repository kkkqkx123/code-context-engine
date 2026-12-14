//! Interactive relation canvas for the graph panel.
//!
//! The widget owns one answer's topology plus its viewport. Painting is
//! delegated to the `compograph` paint plans, which take fully resolved screen
//! geometry: this module only decides positions, colours and what the pointer
//! did. Layout runs once per answer, not per frame.

use std::collections::HashMap;

use compograph_graph::{AdjacencySnapshot, FixedNodes, NodeIndex, Positions};
use compograph_host_gpui::graph_view;
use compograph_interact::{PanState, drag_position, wheel_zoom_factor};
use compograph_layout::{ForceOptions, ForceSimulation};
use compograph_render::WaypointStore;
use compograph_render::{
    COMPOUND_PADDING, Camera, DetailLevel, EDGE_AGGREGATION_THRESHOLD, EdgeDash, EdgePaintOptions,
    EdgeStyle, ExportRequest, ExportScope, ExportSnapshot, GraphTokens, HIGHLIGHT_EDGE_TINT,
    HOVER_NODE_FILL, ImageCache, LabelStyle, LodParams, NodeContent, NodeFill, NodeShape, NodeStyle,
    PaintedContainer, SELECTED_NODE_FILL, build_minimap, encode_png, export_pixels,
    paint_arrows_for_level, paint_edge_labels_for, paint_edges_for, paint_labels_for,
    paint_nodes_for_level, scc_fill, world_viewport_rect,
};
use compograph_types::{Point2, Rect, Vec2};
use gpui_kit::{
    Bounds, Context, CursorStyle, EventEmitter, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Render, ScrollDelta,
    ScrollEvent, Styled as _, Task, Window, div,
};

use crate::design_tokens::{self, Section};
use crate::graph::model::{self, CanvasNode, LayoutKind, NODE_HALF_EXTENT, Topology};

/// Requests the canvas sends to its host panel.

mod events;
mod layout_consts;
mod interaction;
mod paint;
mod palette;
mod render;
mod state;

#[cfg(test)]
mod tests;

pub use events::CanvasEvent;
pub use state::GraphCanvas;
pub(crate) use layout_consts::{FIT_PADDING, SCROLL_PIXELS_PER_LINE};
pub(crate) use palette::{DEFAULT_FILL, DEFAULT_STROKE, IMPACT_STROKE, palette};
