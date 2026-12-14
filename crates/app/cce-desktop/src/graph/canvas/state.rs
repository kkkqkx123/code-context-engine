//! Canvas state.

use super::*;

/// Painted topology plus its camera and pointer state.
pub struct GraphCanvas {
    pub(crate) topology: Topology,
    pub(crate) layout_kind: LayoutKind,
    pub(crate) positions: Positions,
    pub(crate) camera: Camera,
    pub(crate) bounds: Option<Bounds<Pixels>>,
    pub(crate) viewport: Vec2,
    pub(crate) pan: PanState,
    pub(crate) hovered: Option<usize>,
    pub(crate) selected: Option<usize>,
    pub(crate) fit_pending: bool,
    /// Relation text per endpoint pair, indexed once per answer instead of on
    /// every frame.
    pub(crate) relations: HashMap<(usize, usize), String>,
    /// Confidence text per endpoint pair, mirroring `relations` for styling.
    pub(crate) edge_confidence: HashMap<(usize, usize), String>,
    /// Node degree per canvas index, driving the node size.
    pub(crate) degrees: Vec<usize>,
    /// Dragged nodes, pinned while the surrounding layout settles.
    pub(crate) fixed: FixedNodes,
    /// In-progress node drag: node index plus the grab offset in model units.
    pub(crate) drag: Option<(usize, Vec2)>,
    /// Monotonic run id; stale background chunks drop instead of painting.
    pub(crate) generation: u64,
    /// In-flight background refinement, held so replacing it cancels the run.
    pub(crate) refine_task: Option<Task<()>>,
    /// True while the pointer steers the minimap overview instead of the canvas.
    pub(crate) minimap_drag: bool,
    /// Cached community id per node plus the answer hash it was computed for.
    pub(crate) communities: Vec<usize>,
    pub(crate) communities_fingerprint: u64,
    /// Per community id, true when the community is big enough to dye.
    ///
    /// Singleton communities carry no grouping information; dyeing each a
    /// saturated fill turns the canvas into confetti, so they fall back to
    /// the type palette while real communities keep their colour.
    pub(crate) significant: Vec<bool>,
    /// Whether community colours and container boxes are drawn.
    pub(crate) cluster_enabled: bool,
    /// Relation domains kept visible; hidden-domain edges are not drawn.
    pub(crate) visible_domains: Vec<String>,
    /// Case-insensitive substring highlighting matching nodes.
    pub(crate) search: String,
    /// Whether every edge carries its relation label.
    pub(crate) show_edge_labels: bool,
    /// Node ids or labels flagged as direct impact of a changed scope.
    pub(crate) impact_direct: Vec<String>,
    /// Node ids or labels flagged as transitive impact.
    pub(crate) impact_indirect: Vec<String>,
    /// Nodes removed by the panel's ceiling on the last answer.
    pub(crate) dropped: usize,
    /// Current paint detail, selected per frame from zoom and visible count.
    pub(crate) level: DetailLevel,
    /// Thresholds mapping zoom and visible count to a paint detail.
    pub(crate) lod: LodParams,
    /// Decoded node-image pixels keyed by path. The code graph carries no
    /// image nodes today, so this stays empty and every node keeps its solid
    /// fill; the field exists so the render/export calls satisfy the kernel
    /// contract without allocating a cache per frame.
    pub(crate) images: ImageCache,
}

impl EventEmitter<CanvasEvent> for GraphCanvas {}
