//! Tab, direction, level, presentation and scope key tables.

/// Operation tabs, in display order.
pub(crate) const TABS: [&str; 10] = [
    "graph.tab.ego",
    "graph.tab.path",
    "graph.tab.subgraph",
    "graph.tab.components",
    "graph.tab.cycles",
    "graph.tab.impact",
    "graph.tab.module",
    "graph.tab.structural",
    "graph.tab.entityImpact",
    "graph.tab.export",
];

pub(crate) const DIRECTION_KEYS: [&str; 3] = ["graph.dir.both", "graph.dir.out", "graph.dir.in"];
pub(crate) const LEVEL_KEYS: [&str; 2] = ["graph.level.entity", "graph.level.file"];
/// Presentation modes: the tables stay the default, the canvas is opt-in.
pub(crate) const PRESENTATION_KEYS: [&str; 2] = ["graph.view.table", "graph.view.canvas"];
/// Export scopes in display order: the whole graph, then the live viewport.
pub(crate) const SCOPE_KEYS: [&str; 2] = ["graph.canvas.exportFull", "graph.canvas.exportViewport"];
pub(crate) const STRUCTURAL_KEYS: [&str; 8] = [
    "graph.kind.trait_bound",
    "graph.kind.child_elements",
    "graph.kind.parent_element",
    "graph.kind.event_handlers",
    "graph.kind.handler_elements",
    "graph.kind.parameter_bindings",
    "graph.kind.template_references",
    "graph.kind.template_ref_owners",
];
