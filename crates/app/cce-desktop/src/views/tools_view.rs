//! Tools panel: folding, compression, diagnosis, keyword search and symbol
//! navigation (symbols, references, definition).
//!
//! Snippet tools work on text typed into the panel; file tools resolve against
//! the indexed project and therefore need the active scope.

use cce_api::models::{
    BatchCompressResponse, BatchFoldResponse, CompressResult, DiagnoseResult,
    FindReferencesResponse, FoldResponse, GetSymbolsResponse, GotoDefinitionResponse,
    KeywordSearchResult,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px,
};

use crate::components::{
    Cell, Column, Tone, choice_row, data_grid, empty_state, failure_block_with_panel_retry, field,
    field_group, hint, page_body, panel_header, skeleton_rows, stack, surface,
};
use crate::connection::ClientStore;
use crate::i18n::{locale, t};
use crate::metrics::CARD_RADIUS;
use crate::services::history::{self, HistoryKind};
use crate::services::request::{self, Load};
use crate::services::tools_service;
use crate::state::AppState;
use crate::views::PanelKind;

pub(crate) const TOOL_TABS: [&str; 9] = [
    "tools.tab.fold",
    "tools.tab.compress",
    "tools.tab.diagnose",
    "tools.tab.keyword",
    "tools.tab.symbols",
    "tools.tab.references",
    "tools.tab.definition",
    "tools.tab.foldBatch",
    "tools.tab.compressBatch",
];

mod actions;
mod answer;
mod parts;
mod state;
mod view;

pub(crate) use answer::ToolAnswer;
pub use state::ToolsView;
