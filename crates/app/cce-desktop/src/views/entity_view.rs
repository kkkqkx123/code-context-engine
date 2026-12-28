//! Entity panel: detail, call relations, call chains, call paths, class
//! relations and classification statistics for one stable symbol id.
//!
//! A name lookup runs the entity index first, so a symbol can be reached
//! without knowing its stable id in advance.

use cce_api::models::{
    CallChainResponse, CallPathResponse, ClassImplementationsResponse, ClassInheritanceResponse,
    ClassificationRelationsResponse, ClassificationStatsResponse, EntitySearchResponse,
    FunctionCallersResponse, FunctionCallsResponse, FunctionDetailResponse,
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div,
};

use crate::components::{
    Cell, Column, Tone, choice_row, data_grid, empty_state, failure_block_with_panel_retry, field,
    field_group, hint, page_body, panel_header, skeleton_rows, stack, stale_epoch, surface,
};
use crate::connection::ClientStore;
use crate::i18n::{locale, t};
use crate::navigator::Target;
use crate::services::entity_service::{self, CHAIN_DIRECTIONS, ChainFilter};
use crate::services::history::{self, HistoryKind};
use crate::services::refresh;
use crate::services::request::{self, Load};
use crate::services::search_service;
use crate::state::AppState;
use crate::views::PanelKind;

mod actions;
mod answer;
mod keys;
mod parts;
mod state;
mod table;
mod view;

pub(crate) use answer::EntityAnswer;
pub(crate) use keys::{DIRECTION_KEYS, ENTITY_TABS};
pub use state::EntityView;
pub(crate) use table::{call_columns, call_row};
