//! Dashboard panel: search entry, recent queries, status KPIs and shortcuts.
//!
//! The dashboard is the landing panel after connecting. It reads the shared
//! application state and the persisted search history, so it issues no extra
//! requests of its own. Every shortcut is a cross-panel navigation target,
//! which keeps the panel independent of the dock and the window layout.

use gpui_kit::component::{
    Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, px,
};

use crate::components::{hint, page_body, panel_header, stack, stat_line, surface};
use crate::i18n::{locale, t};
use crate::navigator::Target;
use crate::services::history::{self, HistoryKind};
use crate::state::AppState;

/// Panels offered as one-click shortcuts on the dashboard.
const SHORTCUTS: [crate::views::PanelKind; 5] = [
    crate::views::PanelKind::Projects,
    crate::views::PanelKind::Search,
    crate::views::PanelKind::Graph,
    crate::views::PanelKind::Entities,
    crate::views::PanelKind::Storage,
];

pub struct HomeView {
    query: Entity<InputState>,
    history: Vec<String>,
}

impl HomeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = locale(cx);
        let query = cx
            .new(|cx| InputState::new(window, cx).placeholder(t("home.searchPlaceholder", locale)));
        Self {
            query,
            history: history::entries(HistoryKind::Search, cx),
        }
    }

    fn navigate(&self, target: Target, cx: &mut Context<Self>) {
        AppState::global(cx).update(cx, |state, cx| {
            state.navigate(target, cx);
        });
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let query = self.query.read(cx).value().trim().to_string();
        if query.is_empty() {
            return;
        }
        self.navigate(
            Target::SearchQuery {
                query: SharedString::from(query),
            },
            cx,
        );
    }

    fn run_recent(&self, query: String, cx: &mut Context<Self>) {
        if query.trim().is_empty() {
            return;
        }
        self.navigate(
            Target::SearchQuery {
                query: SharedString::from(query),
            },
            cx,
        );
    }

    fn render_kpis(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        let state = AppState::global(cx).read(cx);
        let project_count = state.projects().len();
        let status = match state.status {
            crate::state::ConnectionStatus::Connected => t("home.ok", locale).to_string(),
            crate::state::ConnectionStatus::Unhealthy => t("home.degraded", locale).to_string(),
            crate::state::ConnectionStatus::Connecting => t("home.connecting", locale).to_string(),
            crate::state::ConnectionStatus::Disconnected => t("home.down", locale).to_string(),
        };
        let active = state
            .active_project()
            .map(|project| project.label().to_string())
            .unwrap_or_else(|| "\u{2014}".to_string());
        let kpis = [
            (t("home.projects", locale), project_count.to_string()),
            (t("home.server", locale), status),
            (t("home.activeProject", locale), active),
            (
                t("home.recentQueries", locale),
                self.history.len().to_string(),
            ),
        ];
        let mut row = h_flex().gap_2().w_full().flex_wrap();
        for (label, value) in kpis {
            row = row.child(surface(cx).w(px(240.)).child(stat_line(label, value, cx)));
        }
        row
    }

    fn render_search(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        let mut block = surface(cx).child(
            h_flex()
                .gap_2()
                .items_center()
                .child(Input::new(&self.query).flex_1())
                .child(
                    Button::new("home-search-run")
                        .primary()
                        .label(t("search.search", locale))
                        .on_click(cx.listener(|this, _, _, cx| this.run_search(cx))),
                ),
        );

        if !self.history.is_empty() {
            let mut chips = h_flex().gap_2().flex_wrap().mt_2();
            for entry in self.history.iter().take(6) {
                let label = SharedString::from(entry.clone());
                let value = entry.clone();
                chips = chips.child(
                    Button::new(format!("home-recent-{entry}"))
                        .ghost()
                        .small()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_recent(value.clone(), cx);
                        })),
                );
            }
            block = block.child(chips);
        }
        block
    }

    fn render_shortcuts(&self, cx: &Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        let mut grid = h_flex().gap_2().w_full().flex_wrap();
        for kind in SHORTCUTS {
            grid = grid.child(
                surface(cx)
                    .w(px(240.))
                    .child(
                        Button::new(format!("home-shortcut-{}", kind.panel_name()))
                            .ghost()
                            .label(kind.label(locale))
                            .accessibility_label(format!(
                                "{} — {}",
                                kind.label(locale),
                                t("home.shortcutHint", locale)
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate(Target::Panel { kind }, cx);
                            })),
                    )
                    .child(hint(kind.panel_name(), cx)),
            );
        }
        surface(cx)
            .child(hint(t("home.shortcutsSubtitle", locale), cx))
            .child(grid)
    }
}

impl Render for HomeView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        page_body("home")
            .child(panel_header(
                t("home.title", locale),
                Some(SharedString::from(t("home.subtitle", locale))),
                None,
                cx,
            ))
            .child(
                stack()
                    .child(self.render_search(cx))
                    .child(self.render_kpis(cx))
                    .child(self.render_shortcuts(cx)),
            )
    }
}
