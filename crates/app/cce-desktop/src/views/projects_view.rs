//! Projects panel: list, create, remove, index and inspect configuration.
//!
//! This panel also owns the project scope the other panels query within:
//! switching the active project here changes what every project-bound panel
//! sends on its next run.

use cce_api::models::{CreateProjectRequest, ProjectConfig, ProjectConfigGetResponse};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px,
};

use crate::components::{
    Cell, Column, Tone, actions, data_grid, empty_state, failure_block_with_panel_retry, field,
    field_group, hint, notice, page_body, panel_header, skeleton_rows, surface, toast,
};
use crate::components::{Confirm, confirm_bar};
use crate::connection::ClientStore;
use crate::i18n::{locale, t};
use crate::metrics::CARD_RADIUS;
use crate::services::project_service;
use crate::services::request::{self, Load};
use crate::state::{AppState, ProjectEntry};
use crate::views::PanelKind;

pub struct ProjectsView {
    name: Entity<InputState>,
    root_path: Entity<InputState>,
    extensions: Entity<InputState>,
    projects: Load<Vec<ProjectConfig>>,
    config: Load<ProjectConfigGetResponse>,
    /// Outcome of the last mutating command, as (success, catalogue key).
    outcome: Option<(bool, &'static str)>,
    /// Deletion is armed before it runs; nothing else in this panel is.
    confirm: Confirm,
    busy: bool,
    /// Guards against a superseded list load overwriting a newer result.
    refresh_seq: u64,
}

impl ProjectsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let locale = crate::i18n::locale(cx);
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("projects.namePlaceholder", locale))
        });
        let root_path = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("projects.pathPlaceholder", locale))
        });
        let extensions = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("projects.extensionsPlaceholder", locale))
        });
        Self {
            name,
            root_path,
            extensions,
            projects: Load::idle(),
            config: Load::idle(),
            outcome: None,
            confirm: Confirm::none(),
            busy: false,
            refresh_seq: 0,
        }
    }

    fn client(cx: &Context<Self>) -> Option<cce_client::Client> {
        ClientStore::client(cx)
    }

    /// Reload the list and republish the scope so other panels see the change.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.projects = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        self.projects.begin();
        self.refresh_seq = self.refresh_seq.wrapping_add(1);
        let seq = self.refresh_seq;
        cx.notify();
        let task = project_service::list(cx, client);
        request::spawn_into(cx, task, move |this, outcome, cx| {
            if this.refresh_seq != seq {
                return;
            }
            match outcome {
                Ok(response) => {
                    let entries: Vec<ProjectEntry> = response
                        .projects
                        .iter()
                        .filter_map(project_service::entry)
                        .collect();
                    AppState::global(cx).update(cx, |state, cx| state.set_projects(entries, cx));
                    this.projects = Load::Ready(response.projects);
                }
                Err(error) => this.projects = Load::settle(Err(error)),
            }
            cx.notify();
        });
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.outcome = Some((false, "error.notConnected"));
            cx.notify();
            return;
        };
        let root_path = self.root_path.read(cx).value().trim().to_string();
        if root_path.is_empty() {
            self.outcome = Some((false, "projects.pathRequired"));
            cx.notify();
            return;
        }
        let name = self.name.read(cx).value().trim().to_string();
        let request = CreateProjectRequest {
            name: if name.is_empty() { None } else { Some(name) },
            root_path,
            extensions: crate::services::split_list(&self.extensions.read(cx).value()),
            exclude_dirs: Vec::new(),
            respect_gitignore: true,
            ignore_patterns: Vec::new(),
            supply_mode: None,
        };
        self.busy = true;
        self.outcome = None;
        cx.notify();
        let task = project_service::create(cx, client, request);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.busy = false;
            match outcome {
                Ok(_) => {
                    this.outcome = Some((true, "projects.created"));
                    toast::push_key("projects.created", true, cx);
                    this.refresh(cx);
                }
                Err(error) => {
                    let failure = request::Failure::from_error(&error);
                    this.outcome = Some((false, failure.key));
                    toast::push_key(failure.key, false, cx);
                }
            }
            cx.notify();
        });
    }

    fn delete_active(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.outcome = Some((false, "error.notConnected"));
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.outcome = Some((false, "projects.noneActive"));
            cx.notify();
            return;
        };
        self.busy = true;
        self.outcome = None;
        cx.notify();
        let task = project_service::delete(cx, client, project_id);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.busy = false;
            match outcome {
                Ok(_) => {
                    this.outcome = Some((true, "projects.deleted"));
                    toast::push_key("projects.deleted", true, cx);
                    this.config = Load::idle();
                    this.refresh(cx);
                }
                Err(error) => {
                    let failure = request::Failure::from_error(&error);
                    this.outcome = Some((false, failure.key));
                    toast::push_key(failure.key, false, cx);
                }
            }
            cx.notify();
        });
    }

    /// Save the editable basics of the active project.
    ///
    /// Only the fields the panel shows are sent: an update that omitted a
    /// field would leave it untouched, but sending empty vectors would clear
    /// the exclusion list, so untouched fields stay out of the request.
    fn save_basics(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.outcome = Some((false, "error.notConnected"));
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.outcome = Some((false, "projects.noneActive"));
            cx.notify();
            return;
        };
        let name = crate::services::optional_text(&self.name.read(cx).value());
        let extensions = crate::services::split_list(&self.extensions.read(cx).value());
        let request = cce_api::models::UpdateProjectRequest {
            name,
            extensions: if extensions.is_empty() {
                None
            } else {
                Some(extensions)
            },
            exclude_dirs: None,
            respect_gitignore: None,
            ignore_patterns: None,
            supply_mode: None,
        };
        self.busy = true;
        self.outcome = None;
        cx.notify();
        let task = project_service::update(cx, client, project_id, request);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.busy = false;
            match outcome {
                Ok(_) => {
                    this.outcome = Some((true, "projects.updated"));
                    toast::push_key("projects.updated", true, cx);
                    this.refresh(cx);
                    this.load_config(cx);
                }
                Err(error) => {
                    let failure = request::Failure::from_error(&error);
                    this.outcome = Some((false, failure.key));
                    toast::push_key(failure.key, false, cx);
                }
            }
            cx.notify();
        });
    }

    fn index_active(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.outcome = Some((false, "error.notConnected"));
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.outcome = Some((false, "projects.noneActive"));
            cx.notify();
            return;
        };
        self.busy = true;
        self.outcome = None;
        cx.notify();
        let task = project_service::index(cx, client, project_id);
        request::spawn_into(cx, task, move |this, outcome, cx| {
            this.busy = false;
            match outcome {
                Ok(response) => {
                    this.outcome = Some((true, "projects.indexDone"));
                    toast::push_key("projects.indexDone", true, cx);
                    log::info!(
                        "project {project_id} indexed {} files / {} entities",
                        response.files_indexed,
                        response.total_entities
                    );
                }
                Err(error) => {
                    let failure = request::Failure::from_error(&error);
                    this.outcome = Some((false, failure.key));
                    toast::push_key(failure.key, false, cx);
                }
            }
            cx.notify();
        });
    }

    fn load_config(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.config = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.outcome = Some((false, "projects.noneActive"));
            cx.notify();
            return;
        };
        self.config.begin();
        cx.notify();
        let task = project_service::config(cx, client, project_id);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.config = Load::settle(outcome);
            cx.notify();
        });
    }

    fn reload_config(&mut self, cx: &mut Context<Self>) {
        let Some(client) = Self::client(cx) else {
            self.outcome = Some((false, "error.notConnected"));
            cx.notify();
            return;
        };
        let Some(project_id) = AppState::global(cx).read(cx).active_project_id() else {
            self.outcome = Some((false, "projects.noneActive"));
            cx.notify();
            return;
        };
        self.busy = true;
        self.outcome = None;
        cx.notify();
        let task = project_service::reload(cx, client, project_id);
        request::spawn_into(cx, task, |this, outcome, cx| {
            this.busy = false;
            match outcome {
                Ok(_) => {
                    this.outcome = Some((true, "projects.reloaded"));
                    toast::push_key("projects.reloaded", true, cx);
                }
                Err(error) => {
                    let failure = request::Failure::from_error(&error);
                    this.outcome = Some((false, failure.key));
                    toast::push_key(failure.key, false, cx);
                }
            }
            cx.notify();
        });
    }

    /// Switch the active project without leaving the panel.
    fn scope_buttons(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = AppState::global(cx);
        let state = state.read(cx);
        let projects = state.projects();
        if projects.is_empty() {
            return hint(t("projects.noneActive", locale(cx)), cx).into_any_element();
        }
        let active = state.active_project_id();
        let mut row = h_flex().gap_1().flex_wrap();
        for project in projects {
            let project_id = project.id;
            let selected = active == Some(project_id);
            let mut button = Button::new(format!("scope-{project_id}"))
                .small()
                .label(project.label())
                .selected(selected)
                .on_click(cx.listener(move |_, _, _, cx| {
                    AppState::global(cx)
                        .update(cx, |state, cx| state.select_project(project_id, cx));
                }));
            button = if selected {
                button.primary()
            } else {
                button.ghost()
            };
            row = row.child(button);
        }
        row.into_any_element()
    }

    fn render_rows(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale(cx);
        let active = AppState::global(cx).read(cx).active_project_id();
        let columns = [
            Column::grow(t("projects.colName", locale)),
            Column::fixed(t("projects.colId", locale), 60.0),
            Column::grow(t("projects.colRoot", locale)),
            Column::fixed(t("projects.colLastIndexed", locale), 150.0),
        ];
        let Some(projects) = self.projects.ready() else {
            return div().into_any_element();
        };
        let rows: Vec<Vec<Cell>> = projects
            .iter()
            .map(|project| {
                let is_active = active == Some(project.project_id);
                vec![
                    Cell::toned(
                        SharedString::from(project.name.clone()),
                        if is_active { Tone::Info } else { Tone::Normal },
                    ),
                    Cell::muted(SharedString::from(project.project_id.to_string())),
                    Cell::muted(SharedString::from(project.root_path.clone())),
                    Cell::muted(SharedString::from(
                        project
                            .last_indexed
                            .clone()
                            .unwrap_or_else(|| "—".to_string()),
                    )),
                ]
            })
            .collect();
        surface(cx)
            .child(data_grid(PanelKind::Projects, &columns, &rows, &mut *cx))
            .into_any_element()
    }

    fn config_block(&self, cx: &Context<Self>) -> AnyElement {
        let locale = locale(cx);
        match &self.config {
            Load::Idle => hint(t("projects.configIdle", locale), cx).into_any_element(),
            Load::Loading => skeleton_rows(3, cx).into_any_element(),
            Load::Failed(failure) => {
                failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| {
                    this.load_config(cx)
                })
                .into_any_element()
            }
            Load::Ready(response) => {
                let text = match serde_json::to_string_pretty(&response.config) {
                    Ok(text) => text,
                    Err(err) => format!("configuration is not renderable: {err}"),
                };
                div()
                    .w_full()
                    .p_3()
                    .rounded(px(CARD_RADIUS))
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .child(SharedString::from(text))
                    .into_any_element()
            }
        }
    }

    fn list_block(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale(cx);
        match &self.projects {
            Load::Idle => empty_state(
                t("projects.emptyTitle", locale),
                Some(SharedString::from(t("projects.emptyHint", locale))),
                None,
                cx,
            )
            .into_any_element(),
            Load::Loading => skeleton_rows(3, cx).into_any_element(),
            Load::Failed(failure) => {
                failure_block_with_panel_retry(failure, locale, cx, |this, _, cx| this.refresh(cx))
                    .into_any_element()
            }
            Load::Ready(projects) if projects.is_empty() => empty_state(
                t("projects.emptyTitle", locale),
                Some(SharedString::from(t("projects.emptyHint", locale))),
                None,
                cx,
            )
            .into_any_element(),
            Load::Ready(_) => {
                let rows = self.render_rows(cx);
                let management = actions()
                    .child(
                        Button::new("projects-index")
                            .small()
                            .label(t("projects.indexNow", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.index_active(cx))),
                    )
                    .child(
                        Button::new("projects-config")
                            .small()
                            .label(t("projects.loadConfig", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.load_config(cx))),
                    )
                    .child(
                        Button::new("projects-reload")
                            .small()
                            .label(t("projects.reloadConfig", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.reload_config(cx))),
                    )
                    .child(
                        Button::new("projects-save-basics")
                            .small()
                            .label(t("projects.saveBasics", locale))
                            .on_click(cx.listener(|this, _, _, cx| this.save_basics(cx))),
                    )
                    .child(
                        Button::new("projects-delete")
                            .small()
                            .danger()
                            .selected(self.confirm.is_armed(0))
                            .label(t("projects.delete", locale))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if this.confirm.request(0) {
                                    this.delete_active(cx);
                                } else {
                                    cx.notify();
                                }
                            })),
                    );
                let confirm_block = if self.confirm.is_armed(0) {
                    Some(confirm_bar(
                        "confirm-project-delete",
                        SharedString::from(t("projects.confirmDelete", locale)),
                        locale,
                        cx,
                        cx.listener(|this, _, _, cx| {
                            this.confirm.cancel();
                            this.delete_active(cx);
                        }),
                        cx.listener(|this, _, _, cx| {
                            this.confirm.cancel();
                            cx.notify();
                        }),
                    ))
                } else {
                    None
                };
                v_flex()
                    .gap_3()
                    .w_full()
                    .child(rows)
                    .child(management)
                    .children(confirm_block)
                    .into_any_element()
            }
        }
    }
}

impl Render for ProjectsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        let busy = self.busy;

        let header_actions = actions()
            .child(
                Button::new("projects-refresh")
                    .small()
                    .label(t("common.refresh", locale))
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(
                Button::new("projects-create")
                    .small()
                    .primary()
                    .label(t("projects.create", locale))
                    .loading(busy)
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
            );

        let form = field_group(cx)
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(field(
                        t("projects.name", locale),
                        Input::new(&self.name),
                        cx,
                    ))
                    .child(field(
                        t("projects.rootPath", locale),
                        Input::new(&self.root_path),
                        cx,
                    ))
                    .child(field(
                        t("projects.extensions", locale),
                        Input::new(&self.extensions),
                        cx,
                    )),
            )
            .child(hint(t("projects.extensionsHint", locale), cx));

        let scope_row = v_flex()
            .gap_2()
            .child(hint(t("projects.scope", locale), cx))
            .child(self.scope_buttons(cx));

        let outcome_row = self
            .outcome
            .map(|(positive, key)| notice(t(key, locale), positive, cx));

        let body = v_flex()
            .gap_4()
            .w_full()
            .child(scope_row)
            .child(form)
            .child(self.list_block(cx))
            .child(self.config_block(cx));

        page_body("projects")
            .child(panel_header(
                t("projects.title", locale),
                Some(SharedString::from(t("projects.subtitle", locale))),
                Some(header_actions.into_any_element()),
                cx,
            ))
            .child(body)
            .children(outcome_row)
    }
}
