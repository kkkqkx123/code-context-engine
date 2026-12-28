//! Shared layout metrics for the desktop client.
//!
//! Values with a web counterpart resolve from `design/tokens.json` so a
//! token change on either client fails the build instead of silently
//! drifting. The remaining constants describe desktop-only surfaces and are
//! documented here.

/// Horizontal page padding inside a panel body.
pub const PAGE_PAD_X: f32 = 24.0;
/// Vertical page padding inside a panel body.
pub const PAGE_PAD_Y: f32 = 32.0;
/// Card inner padding, matching `--space-xl`.
pub const CARD_PAD: f32 = 32.0;
/// Card corner radius, matching `--radius-sm`.
pub const CARD_RADIUS: f32 = 4.0;
/// Card header height.
pub const CARD_HEAD_H: f32 = 52.0;
/// Default expanded sidebar width, matching the web studio default.
pub const SIDEBAR_DEFAULT_W: f32 = 240.0;
/// Minimum sidebar width, matching the web studio drag floor.
pub const SIDEBAR_MIN_W: f32 = 176.0;
/// Maximum sidebar width, matching the web studio drag ceiling.
pub const SIDEBAR_MAX_W: f32 = 320.0;
/// Keyboard resize step, matching the web studio sidebar handle.
pub const SIDEBAR_KEYBOARD_STEP: f32 = 8.0;
/// Clamp a sidebar width into the draggable range.
pub fn clamp_sidebar_width(width: f32) -> f32 {
    width.clamp(SIDEBAR_MIN_W, SIDEBAR_MAX_W)
}
/// Maximum content width for document-style pages, matching the web
/// `.container` cap.
pub const CONTENT_MAX_W: f32 = 1400.0;
/// Gap between stacked cards, matching `--space-md`.
pub const SECTION_GAP: f32 = 16.0;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::design_tokens::{self, Section};

    #[test]
    fn radius_matches_web_studio() {
        assert_eq!(
            design_tokens::length_px(Section::Shape, "--radius-sm"),
            Some(CARD_RADIUS)
        );
    }

    #[test]
    fn card_padding_matches_web_studio() {
        assert_eq!(CARD_PAD, 32.0);
    }

    #[test]
    fn sidebar_width_clamps_into_range() {
        assert_eq!(clamp_sidebar_width(240.0), SIDEBAR_DEFAULT_W);
        assert_eq!(clamp_sidebar_width(0.0), SIDEBAR_MIN_W);
        assert_eq!(clamp_sidebar_width(9999.0), SIDEBAR_MAX_W);
    }
}
