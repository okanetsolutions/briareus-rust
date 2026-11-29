//! The sidebar's drawing pieces after the look-and-feel refresh: the accent pill, the square icon button, the list
//! row's rounded hover and selection fill with its hairline, the two-line row's status dot, and the volume slider.
//!
//! They draw only from the palette (`theme()`), blending tokens for tints, and scale with `px` like the rest of the
//! sidebar. Each is named and shaped so it can move into theme.rs once the other screens share it.

use crate::canvas::Canvas;
use crate::theme::{
    Color, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, FontId, blend, px, theme, theme_status_color,
};
use windows::Win32::Foundation::RECT;

/// The refresh's corner radius for buttons, rows, pills and inputs.
pub const RADIUS_CONTROL: i32 = 8;

/// Segoe Fluent Icons' outline folder, for project rows.
pub const GLYPH_FOLDER: char = '\u{E8B7}';
/// Segoe Fluent Icons' left chevron, for "‹ All projects".
pub const GLYPH_CHEVRON_LEFT: char = '\u{E76B}';

/// How strongly a selected row is tinted, over the sidebar: a scope (the open project) and a single row.
pub const TINT_SCOPE: f64 = 0.35;
pub const TINT_ROW: f64 = 0.20;

/// The accent at `alpha` over the sidebar: the selected row's fill (spec: "accent at ~35% over the sidebar").
pub fn accent_tint(alpha: f64) -> Color {
    let t = theme();
    blend(t.accent, t.sidebar, alpha)
}

/// A primary action as an accent-filled pill with its label in the on-accent colour, centred; hovered, it takes the
/// pressed accent.
pub fn paint_accent_pill(cv: &mut Canvas, rc: &RECT, label: &str, hovered: bool) {
    let t = theme();
    let fill = if hovered { blend(t.accent_dim, t.accent, 0.5) } else { t.accent };
    cv.fill_round_rect(rc, px(RADIUS_CONTROL), fill, fill);
    let mut r = RECT { left: rc.left + px(8), right: rc.right - px(8), ..*rc };
    cv.draw_text(label, &mut r, FontId::BodySemibold, t.on_accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
}

/// A square icon button's plate: the raise fill with an 8px radius, a little lighter while hovered, and an accent
/// border while what it opens is on show. The caller draws the icon over it.
pub fn paint_icon_button_plate(cv: &mut Canvas, rc: &RECT, active: bool, hovered: bool) {
    let t = theme();
    let fill = if hovered { blend(t.field, t.raise, 0.6) } else { t.raise };
    let border = if active { t.accent } else { fill };
    cv.fill_round_rect(rc, px(RADIUS_CONTROL), fill, border);
}

/// A list row's background: an accent tint at `tint` when selected, the raise colour when hovered, else nothing.
/// Returns whether it filled, so the caller can leave its hairline out under a fill.
pub fn paint_row_fill(cv: &mut Canvas, rc: &RECT, hovered: bool, selected: bool, tint: f64) -> bool {
    let t = theme();
    if selected {
        let fill = accent_tint(tint);
        cv.fill_round_rect(rc, px(RADIUS_CONTROL), fill, fill);
        return true;
    }
    if hovered {
        cv.fill_round_rect(rc, px(RADIUS_CONTROL), t.raise, t.raise);
        return true;
    }
    false
}

/// The hairline between list rows, in the line colour, from `left` to `right` on `y`.
pub fn draw_hairline(cv: &mut Canvas, left: i32, right: i32, y: i32) {
    cv.draw_line(left, y, right, y, theme().line);
}

/// A two-line row's status dot (the dashboard's state colours), a little larger than the 7px `.dot` so it reads
/// beside a 15px title.
pub fn draw_row_status_dot(cv: &mut Canvas, cx: i32, cy: i32, status: &str) {
    cv.fill_circle(cx, cy, px(4), theme_status_color(status));
}

/// A horizontal slider on `track` (its full extent; the bar is drawn 4px tall through its middle): the done part in
/// `level_color`, the rest in the line colour, and a round thumb in `thumb_color` at `level` (0...1). Returns the
/// thumb's centre x.
pub fn paint_slider(cv: &mut Canvas, track: &RECT, level: f32, level_color: Color, thumb_color: Color) -> i32 {
    let t = theme();
    let (th, cy) = (px(4), (track.top + track.bottom) / 2);
    let level = level.clamp(0.0, 1.0);
    let fx = track.left + ((track.right - track.left) as f32 * level + 0.5) as i32;
    let bar = RECT { left: track.left, top: cy - th / 2, right: track.right, bottom: cy - th / 2 + th };
    cv.fill_round_rect(&bar, th / 2, t.line, t.line);
    let done = RECT { right: fx, ..bar };
    if done.right > done.left {
        cv.fill_round_rect(&done, th / 2, level_color, level_color);
    }
    cv.fill_circle(fx, cy, px(7), thumb_color);
    fx
}
