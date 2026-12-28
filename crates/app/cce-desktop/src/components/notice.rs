//! Shared feedback blocks: in-flight, skeleton, failure and hint rows.
//!
//! Panels render one of these states around their result area, so a failed call
//! never looks like an empty result and a running call never looks idle. The
//! skeleton reuses the existing four-state load model and the theme's skeleton
//! token; failures can carry a statically typed inline retry action.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    v_flex,
};
use gpui_kit::{App, Context, Div, ParentElement as _, SharedString, Styled as _, Window, div, px};

use crate::i18n::t;
use crate::metrics::SECTION_GAP;
use crate::navigator::Target;
use crate::services::request::Failure;
use crate::settings::Locale;
use crate::state::AppState;

/// Lightweight skeleton rows shown while a panel waits for its first payload.
///
/// Bars keep the same density as the result grid without introducing a fifth
/// load state or a new dependency.
pub fn skeleton_rows(lines: usize, cx: &App) -> Div {
    let theme = cx.theme();
    let mut column = v_flex().gap_2().w_full().p_3();
    for index in 0..lines.clamp(1, 6) {
        let width = match index % 3 {
            0 => px(360.),
            1 => px(260.),
            _ => px(180.),
        };
        column = column.child(
            div()
                .h(px(12.))
                .w(width)
                .max_w_full()
                .rounded(px(crate::metrics::CARD_RADIUS))
                .bg(theme.skeleton),
        );
    }
    column
}

/// Failure block with an inline retry action for retryable errors.
///
/// The callback is statically dispatched so callers keep full type access to
/// their own entity while the shared block stays independent of any panel.
pub fn failure_block_with_retry<F>(
    failure: &Failure,
    locale: Locale,
    retry: Option<F>,
    cx: &App,
) -> Div
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let mut block = failure_block(failure, locale, cx);
    if failure.retryable
        && let Some(retry) = retry
    {
        block = block.child(
            Button::new("failure-retry")
                .small()
                .primary()
                .label(SharedString::from(t("error.retry", locale)))
                .on_click(move |_, window, cx| retry(window, cx)),
        );
    }
    block
}

/// Panel-scoped retry wrapper for `failure_block_with_retry`.
///
/// Captures a weak handle to the panel so the inline retry button re-runs the
/// panel's own load method without adding a new load state or a trait object.
pub fn failure_block_with_panel_retry<V, F>(
    failure: &Failure,
    locale: Locale,
    cx: &Context<V>,
    retry: F,
) -> Div
where
    V: 'static,
    F: Fn(&mut V, &Window, &mut Context<V>) + 'static,
{
    let weak = cx.weak_entity();
    failure_block_with_retry(
        failure,
        locale,
        Some(move |window: &mut Window, cx: &mut App| {
            weak.update(cx, |this, cx| retry(this, window, cx)).ok();
        }),
        cx,
    )
}

/// Failure block: the localised failure class above the transport detail.
///
/// The detail stays untranslated on purpose: it names the method, path and
/// status the server answered with, which is what makes a report actionable.
pub fn failure_block(failure: &Failure, locale: Locale, cx: &App) -> Div {
    let theme = cx.theme();
    let mut block = v_flex()
        .gap_1()
        .p_3()
        .rounded(px(crate::metrics::CARD_RADIUS))
        .border_1()
        .border_color(theme.danger)
        .child(
            div()
                .text_sm()
                .text_color(theme.danger)
                .child(SharedString::from(t(failure.key, locale))),
        );
    if !failure.detail.is_empty() {
        block = block.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(failure.detail.clone()),
        );
    }
    if let Some(code) = &failure.code {
        block = block.child(div().text_xs().text_color(theme.danger).child(code.clone()));
    }
    if let Some(hint) = &failure.hint {
        block = block.child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(hint.clone()),
        );
    }
    if let Some(field) = &failure.field {
        block = block.child(div().text_xs().text_color(theme.muted_foreground).child(
            SharedString::from(format!("{} {field}", t("error.fieldLabel", locale))),
        ));
    }
    if failure.retryable {
        block = block.child(
            div()
                .text_xs()
                .text_color(theme.warning)
                .child(SharedString::from(t("error.retryableHint", locale))),
        );
    }
    if !failure.candidates.is_empty() {
        block = block.child(candidate_row(failure, locale, cx));
    }
    block
}

/// Candidate entities for a failure the server could not resolve alone.
///
/// Picking one opens it in the entity panel, which is where the caller wanted
/// to go in the first place: the seed was ambiguous, not wrong.
fn candidate_row(failure: &Failure, locale: Locale, cx: &App) -> Div {
    let theme = cx.theme();
    let mut list = v_flex().gap_1().w_full().child(
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(SharedString::from(t("common.candidates", locale))),
    );
    for candidate in &failure.candidates {
        let id = candidate.stable_id.clone();
        list = list.child(
            Button::new(SharedString::from(format!("candidate-{id}")))
                .small()
                .ghost()
                .label(SharedString::from(format!(
                    "{} / {} / {}",
                    candidate.scoped_name, candidate.kind, candidate.file_path
                )))
                .on_click(move |_, _, cx| {
                    let id = id.clone();
                    AppState::global(cx).update(cx, |state, cx| {
                        state.navigate(Target::Entity { id: id.into() }, cx);
                    });
                }),
        );
    }
    list
}

/// Muted hint line used under inputs and above result areas.
pub fn hint(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// Warning shown when a payload was served from an older relation epoch than
/// the one the server is on now.
///
/// The result is kept, not reloaded: an automatic reload would collapse a
/// neighbourhood the user just expanded. The caller pairs this note with a
/// replay button, so refreshing stays an explicit act.
pub fn stale_epoch(
    served: Option<i64>,
    current: Option<i64>,
    locale: Locale,
    cx: &App,
) -> Option<Div> {
    let served = served?;
    let current = current?;
    if current <= served {
        return None;
    }
    let theme = cx.theme();
    Some(
        v_flex()
            .gap_1()
            .p_2()
            .rounded(px(crate::metrics::CARD_RADIUS))
            .border_1()
            .border_color(theme.warning)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(SharedString::from(format!(
                        "{} (epoch {served} \u{2192} {current})",
                        t("common.staleEpoch", locale)
                    ))),
            ),
    )
}

/// Success or neutral notice shown after an action completed.
pub fn notice(text: impl Into<SharedString>, positive: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .text_sm()
        .text_color(if positive {
            theme.success
        } else {
            theme.warning
        })
        .child(text.into())
}

/// Vertical stack used by panels to keep result spacing uniform.
pub fn stack() -> Div {
    v_flex().gap(px(SECTION_GAP)).w_full()
}
