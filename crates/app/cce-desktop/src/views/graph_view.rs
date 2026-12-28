//! Graph panel: neighbourhood, path, subgraph, components, cycles, impact,
//! module and structural answers over one project scope.
//!
//! The panel accepts a seed from the search panel through the global slot; the
//! delivery number guards against applying the same hit twice.

use cce_api::models::{
    GraphComponentsResponse, GraphCyclesResponse, GraphEntityImpactResponse, GraphImpactResponse,
    GraphModuleResponse, GraphPathResponse, GraphStructuralResponse, GraphSubgraphResponse,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Div, Entity, FontWeight, Hsla, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div, px, rgb,
};

use crate::components::{
    Cell, Column, Tone, choice_row, data_grid, empty_state, failure_block_with_panel_retry, field,
    field_group, hint, page_body, panel_header, skeleton_rows, stack, stale_epoch, surface, toast,
};
use crate::connection::ClientStore;
use crate::graph::model::{LEGEND_MAX_COMMUNITIES, clamp_limit, pins_survive_layout};
use crate::graph::{CanvasEvent, GraphCanvas, LayoutKind, Topology};
use crate::i18n::{locale, t};
use crate::navigator::Target;
use crate::services::export_service;
use crate::services::graph_service::{self, CYCLE_LEVELS, EGO_DIRECTIONS, STRUCTURAL_KINDS};
use crate::services::history::{self, HistoryKind};
use crate::services::refresh;
use crate::services::request::{self, Load};
use crate::services::time;
use crate::state::AppState;
use crate::views::PanelKind;

mod actions;
mod answer;
mod keys;
mod parts;
mod state;
mod view;

pub(crate) use answer::{CANVAS_HEIGHT, Erased, GraphAnswer};
pub(crate) use keys::{
    DIRECTION_KEYS, LEVEL_KEYS, PRESENTATION_KEYS, SCOPE_KEYS, STRUCTURAL_KEYS, TABS,
};
pub use state::GraphView;
