//! Health panel: the unified probe plus the three backend diagnostics.

use cce_api::models::{
    AdmissionStatsResponse, Bm25HealthResponse, EmbeddingHealthResponse, HealthStatus,
    QdrantHealthResponse,
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{
    AnyElement, App, Context, Div, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};

use crate::components::{
    actions, failure_block_with_retry, hint, page_body, panel_header, skeleton_rows, stack,
    stat_line, surface,
};
use crate::connection::ClientStore;
use crate::i18n::{locale, t};
use crate::services::ops_service;
use crate::services::refresh;
use crate::services::request::{self, Load};

/// The four health payloads the panel shows.
struct Answer {
    health: HealthStatus,
    qdrant: Option<QdrantHealthResponse>,
    embedding: Option<EmbeddingHealthResponse>,
    bm25: Option<Bm25HealthResponse>,
    admission: Option<AdmissionStatsResponse>,
}

pub struct HealthView {
    answer: Load<Answer>,
    /// Guards against a superseded probe writing its result over a newer one.
    load_seq: u64,
}

impl HealthView {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            answer: Load::idle(),
            load_seq: 0,
        }
    }

    /// Probe every health endpoint in one pass.
    ///
    /// The unified probe decides the overall verdict; the three diagnostics are
    /// best-effort and a failure there leaves their block empty instead of
    /// hiding the verdict that did succeed.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let Some(client) = ClientStore::client(cx) else {
            self.answer = Load::Failed(request::Failure::disconnected());
            cx.notify();
            return;
        };
        self.answer.begin();
        self.load_seq = self.load_seq.wrapping_add(1);
        let seq = self.load_seq;
        cx.notify();
        let unified = ops_service::health(cx, client.clone());
        let qdrant = ops_service::health_qdrant(cx, client.clone());
        let embedding = ops_service::health_embedding(cx, client.clone());
        let bm25 = ops_service::health_bm25(cx, client.clone());
        let admission = ops_service::admission_stats(cx, client);
        cx.spawn(async move |this, cx| {
            let health = unified.await;
            let qdrant = qdrant.await.ok();
            let embedding = embedding.await.ok();
            let bm25 = bm25.await.ok();
            let admission = admission.await.ok();
            this.update(cx, |this, cx| {
                if this.load_seq != seq {
                    return;
                }
                this.answer = match health {
                    Ok(health) => Load::Ready(Answer {
                        health,
                        qdrant,
                        embedding,
                        bm25,
                        admission,
                    }),
                    Err(error) => Load::Failed(request::Failure::from_error(&error)),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Re-probe on the next refresh tick.
    pub fn replay(&mut self, cx: &mut Context<Self>) {
        refresh::touch(crate::views::PanelKind::Health, cx);
        self.load(cx);
    }

    fn render_answer(&self, answer: &Answer, cx: &Context<Self>) -> AnyElement {
        let locale = locale(cx);

        let mut block = surface(cx).child(stat_line(
            t("health.overall", locale),
            if answer.health.healthy {
                t("health.healthy", locale).to_string()
            } else {
                t("health.degraded", locale).to_string()
            },
            cx,
        ));
        for (label, status) in [
            ("vector", &answer.health.qdrant),
            ("bm25", &answer.health.bm25),
            ("embedding", &answer.health.embedding),
        ] {
            block = block.child(stat_line(
                label,
                format!(
                    "{} · {}",
                    if status.reachable {
                        t("health.reachable", locale)
                    } else {
                        t("health.unreachable", locale)
                    },
                    status.message
                ),
                cx,
            ));
        }

        let mut diagnostics = v_flex().gap_2().w_full();
        if let Some(qdrant) = &answer.qdrant {
            diagnostics = diagnostics.child(diagnostic_card(
                "qdrant",
                answer.health.qdrant.reachable,
                vec![
                    ("circuit".to_string(), qdrant.circuit_breaker.to_string()),
                    (
                        "points".to_string(),
                        qdrant.diagnostic.points_count.to_string(),
                    ),
                    (
                        "collection".to_string(),
                        qdrant.diagnostic.collection_exists.to_string(),
                    ),
                ],
                cx,
            ));
        }
        if let Some(embedding) = &answer.embedding {
            diagnostics = diagnostics.child(diagnostic_card(
                "embedding",
                answer.health.embedding.reachable,
                vec![
                    (
                        "model".to_string(),
                        embedding.model_name.clone().unwrap_or_default(),
                    ),
                    ("detail".to_string(), embedding.message.clone()),
                ],
                cx,
            ));
        }
        if let Some(bm25) = &answer.bm25 {
            diagnostics = diagnostics.child(diagnostic_card(
                "bm25",
                answer.health.bm25.reachable,
                vec![
                    ("enabled".to_string(), bm25.enabled.to_string()),
                    ("connected".to_string(), bm25.connected.to_string()),
                ],
                cx,
            ));
        }
        if let Some(admission) = &answer.admission {
            let rejected = admission.global.auth_rejections
                + admission.global.scope_rejections
                + admission.global.rate_rejections
                + admission.global.body_rejections
                + admission.global.quota_rejections;
            diagnostics = diagnostics.child(diagnostic_card(
                "admission",
                true,
                vec![
                    (
                        "admitted".to_string(),
                        admission.global.admitted.to_string(),
                    ),
                    ("rejected".to_string(), rejected.to_string()),
                    (
                        "auth rejections".to_string(),
                        admission.global.auth_rejections.to_string(),
                    ),
                ],
                cx,
            ));
        }

        block.child(diagnostics).into_any_element()
    }
}

/// Structured diagnostic block with a status dot, name and key metrics.
///
/// Abnormal probes take the danger border and dot so a degraded backend stands
/// out without parsing a flat hint line.
fn diagnostic_card(
    name: &'static str,
    healthy: bool,
    metrics: Vec<(String, String)>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let indicator = if healthy { theme.success } else { theme.danger };
    let mut card = v_flex()
        .gap_1()
        .p_2()
        .rounded(px(crate::metrics::CARD_RADIUS))
        .border_1()
        .border_color(if healthy { theme.border } else { theme.danger })
        .bg(theme.secondary)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().w(px(6.)).h(px(6.)).rounded_full().bg(indicator))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.foreground)
                        .child(SharedString::from(name)),
                ),
        );
    for (label, value) in metrics {
        card = card.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(SharedString::from(format!("{label}: {value}"))),
        );
    }
    card
}

impl Render for HealthView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locale = locale(cx);
        let header_actions = actions().child(
            Button::new("health-probe")
                .small()
                .primary()
                .label(t("health.probe", locale))
                .loading(self.answer.is_loading())
                .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
        );

        let body = match &self.answer {
            Load::Idle => hint(t("health.idle", locale), cx).into_any_element(),
            Load::Loading => skeleton_rows(3, cx).into_any_element(),
            Load::Failed(failure) => {
                let weak = cx.weak_entity();
                failure_block_with_retry(
                    failure,
                    locale,
                    Some(move |_: &mut Window, cx: &mut App| {
                        weak.update(cx, |this, cx| this.load(cx)).ok();
                    }),
                    cx,
                )
                .into_any_element()
            }
            Load::Ready(answer) => self.render_answer(answer, cx),
        };

        page_body("health")
            .child(panel_header(
                t("health.title", locale),
                Some(SharedString::from(t("health.subtitle", locale))),
                Some(header_actions.into_any_element()),
                cx,
            ))
            .child(stack().child(body))
    }
}
