//! Port of app/screen_projects_toolbar.c: the strip above the list (＋ New session, WhatsApp, Mail, ◉ Status,
//! 📊 Dashboard and ⚑ Findings with their badges), the media player and volume above the foot, the foot itself, and
//! the actions both sidebar screens share.

use super::internal::*;
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::pane::Pane;
use crate::screens::{self, ScreenKind, placeholder};
use crate::sidebar_footer_controls::{FOOT_SIGN_OUT_GLYPH, FooterRects};
use crate::ssh_approvals;
use crate::store;
use crate::theme::{
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FontId, blend, px, rgb, theme,
};
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::WHEEL_DELTA;

/// What a strip button shows instead of text.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StripMark {
    None,
    WhatsApp,
    Mail,
}

struct StripData {
    text: String,
    badge: usize,
    active: bool,
    wide: bool,
    mark: StripMark,
}

fn inside(r: &RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom
}

fn is_empty(r: &RECT) -> bool {
    r.right <= r.left || r.bottom <= r.top
}

/// WhatsApp's mark, which no font has: a green chat bubble with its tail at the lower left, and a white handset.
fn paint_whatsapp_mark(cv: &mut Canvas, rc: &RECT) {
    let green = rgb(0x25, 0xD3, 0x66);
    let (d, cx, cy) = (px(18), (rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
    let bubble = RECT { left: cx - d / 2, top: cy - d / 2, right: cx - d / 2 + d, bottom: cy - d / 2 + d };
    cv.draw_thick_line(bubble.left + px(4), bubble.bottom - px(5), bubble.left + px(1), bubble.bottom, green, px(4));
    cv.fill_round_rect(&bubble, d / 2, green, green);
    cv.draw_glyph('\u{E717}', &bubble, FontId::IconSmall, rgb(0xFF, 0xFF, 0xFF));
}

/// An envelope, which the icon font draws too thinly at this size: a blue body and a white flap.
fn paint_mail_mark(cv: &mut Canvas, rc: &RECT) {
    let (blue, paper) = (rgb(0x3D, 0x8B, 0xF2), rgb(0xFF, 0xFF, 0xFF));
    let (w, h, cx, cy) = (px(16), px(12), (rc.left + rc.right) / 2, (rc.top + rc.bottom) / 2);
    let body = RECT { left: cx - w / 2, top: cy - h / 2, right: cx - w / 2 + w, bottom: cy - h / 2 + h };
    cv.fill_round_rect(&body, px(2), blue, blue);
    let (flap, stroke) = (body.top + h * 58 / 100, px(1) + 1);
    cv.draw_thick_line(body.left + px(2), body.top + px(2), cx, flap, paper, stroke);
    cv.draw_thick_line(body.right - px(3), body.top + px(2), cx, flap, paper, stroke);
}

fn paint_strip(d: &StripData, doc: &Doc, item: &Item, cv: &mut Canvas, rc: &RECT) {
    let t = theme();
    let hovered = doc.item_hovered(item);
    let border = if d.active {
        t.accent
    } else if hovered {
        t.accent_dim
    } else {
        t.line
    };
    cv.fill_round_rect(rc, px(8), t.raise, border);
    match d.mark {
        StripMark::WhatsApp => paint_whatsapp_mark(cv, rc),
        StripMark::Mail => paint_mail_mark(cv, rc),
        StripMark::None if d.wide => {
            let mut r = RECT { left: rc.left + px(6), right: rc.right - px(6), ..*rc };
            cv.draw_text(&d.text, &mut r, FontId::Footnote, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        StripMark::None => {
            let mut r = *rc;
            cv.draw_text(&d.text, &mut r, FontId::Emoji, if d.active { t.accent } else { t.ink }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }
    if d.badge > 0 {
        // `absolute -right-1.5 -top-1.5 min-w-4 rounded-full bg-accent px-1 text-[10px] font-semibold leading-4`
        let n = d.badge.to_string();
        let tw = (text_width(&n, FontId::TinySemibold) + px(8)).max(px(16));
        let mut b = RECT { left: rc.right + px(6) - tw, top: rc.top - px(6), right: rc.right + px(6), bottom: rc.top - px(6) + px(16) };
        cv.fill_round_rect(&b, px(8), t.accent, t.accent);
        cv.draw_text(&n, &mut b, FontId::TinySemibold, t.on_accent, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

fn strip_button(doc: &mut Doc, rc: &RECT, data: StripData, action: i32, tip: Option<&str>) {
    let text = data.text.clone();
    let i = doc.add(rc, Paint::Custom(Box::new(move |doc, item, cv, rc| paint_strip(&data, doc, item, cv, rc))));
    let it = &mut doc.items[i];
    it.action = action;
    it.hand = true;
    if !text.is_empty() {
        it.text = Some(text);
    }
    it.tip = tip.map(str::to_string);
}

/// The strip; `selected` is the detail pane's root id, for the WhatsApp, Mail, 📊 and ⚑ switches' accent
/// (C `screen_projects_sidebar_top`).
pub fn sidebar_top(doc: &mut Doc, selected: Option<&str>) {
    let w = doc.full_width;
    doc.space(px(10));
    let (y, h, iw, gap) = (doc.y, px(STRIP_H), px(ICON_W), px(STRIP_GAP));
    let mail = mail_inbox_offered() || mail_settings_offered();
    // ⚑ Findings holds only SSH approvals: without them it could show nothing.
    let findings = ssh_approvals::offered();
    let icons = STRIP_ICONS + i32::from(mail) + i32::from(findings);
    let icons_w = iw * icons + gap * (icons - 1);
    let is = |id: &str| selected == Some(id);
    let button = |text: &str, wide: bool, badge: usize, active: bool, mark: StripMark| StripData {
        text: text.to_string(),
        badge,
        active,
        wide,
        mark,
    };
    let nr = RECT { left: 0, top: y, right: w - icons_w - gap, bottom: y + h };
    strip_button(doc, &nr, button("\u{FF0B} New session", true, 0, false, StripMark::None), ACT_NEW, None);
    let mut x = w - icons_w;
    let at = |x: i32| RECT { left: x, top: y, right: x + iw, bottom: y + h };
    strip_button(doc, &at(x), button("", false, 0, is("whatsapp"), StripMark::WhatsApp), ACT_WHATSAPP, None);
    x += iw + gap;
    if mail {
        let on = is("mail") || is("mail-settings") || selected.is_some_and(|s| s.starts_with("mail-settings:"));
        strip_button(doc, &at(x), button("", false, 0, on, StripMark::Mail), ACT_MAIL, Some("Mail"));
        x += iw + gap;
    }
    strip_button(doc, &at(x), button("\u{25C9}", false, status_count(), is("status"), StripMark::None), ACT_STATUS, Some("Status"));
    x += iw + gap;
    strip_button(doc, &at(x), button("\u{1F4CA}", false, 0, is("dashboard"), StripMark::None), ACT_DASHBOARD, None);
    x += iw + gap;
    if findings {
        strip_button(doc, &at(x), button("\u{2691}", false, waiting(), is("findings"), StripMark::None), ACT_FINDINGS, None);
    }
    doc.y = y + h;
    doc.space(px(14));
    let (last, bottom) = (doc.items.len(), doc.y);
    doc.pin(last, bottom);
}

fn player_height() -> i32 {
    let st = media_state();
    if !st.available {
        return 0;
    }
    px(6) + 1 + px(8) + px(PLAYER_ROW) + if st.has_volume { px(VOLUME_ROW) } else { 0 } + px(2)
}

/// The speaker for a level: crossed out when muted, then with one to three waves.
fn volume_glyph(st: &MediaState) -> char {
    if st.muted || st.volume <= 0.001 {
        return '\u{E74F}';
    }
    if st.volume < 0.34 {
        '\u{E993}'
    } else if st.volume < 0.67 {
        '\u{E994}'
    } else {
        '\u{E995}'
    }
}

fn volume_paint(cv: &mut Canvas, st: &MediaState, left: i32, right: i32, y: i32, out: &mut FooterRects) {
    let t = theme();
    let (h, cy) = (px(VOLUME_ROW), y + px(VOLUME_ROW) / 2);
    let m = RECT { left: left - px(4), top: y, right: left + px(20), bottom: y + h };
    cv.draw_glyph(volume_glyph(st), &m, FontId::IconSmall, if st.muted { t.muted } else { t.ink });
    out.mute_rc = m;
    // The level in percent at the right, under ⏭; the track between the speaker and it, aligned with the title.
    let pct = format!("{}%", (st.volume * 100.0 + 0.5) as i32);
    let mut tr_rc = RECT { left: right - px(36), top: y, right: right - px(4), bottom: y + h };
    cv.draw_text(&pct, &mut tr_rc, FontId::Caption2, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let (tl, tr, th, knob) = (left + px(24), right - px(36) - px(8), px(4), px(6));
    if tr - tl < px(24) {
        out.volume_rc = RECT::default();
        return;
    }
    let fx = tl + ((tr - tl) as f32 * st.volume + 0.5) as i32;
    let track = RECT { left: tl, top: cy - th / 2, right: tr, bottom: cy - th / 2 + th };
    let done = RECT { right: fx, ..track };
    cv.fill_round_rect(&track, th / 2, t.line, t.line);
    let level = if st.muted {
        blend(t.muted, t.sidebar, 0.6)
    } else if st.spotify {
        rgb(0x1D, 0xB9, 0x54)
    } else {
        t.accent
    };
    if done.right > done.left {
        cv.fill_round_rect(&done, th / 2, level, level);
    }
    cv.fill_circle(fx, cy, knob, if st.muted { t.muted } else { t.ink });
    out.track_left = tl;
    out.track_right = tr;
    out.volume_rc = RECT { left: tl - knob, top: y, right: tr + knob, bottom: y + h };
}

/// Paints the player when a media session is open; returns where the foot goes on.
fn player_paint(cv: &mut Canvas, rc: &RECT, out: &mut FooterRects) -> i32 {
    out.previous_rc = RECT::default();
    out.toggle_rc = RECT::default();
    out.next_rc = RECT::default();
    out.player_rc = RECT::default();
    out.mute_rc = RECT::default();
    out.volume_rc = RECT::default();
    let st = media_state();
    if !st.available {
        return rc.top;
    }
    let t = theme();
    let mut y = rc.top + px(6);
    cv.draw_line(rc.left + px(10), y, rc.right - px(10), y, t.line);
    y += 1 + px(8);
    let (left, right, h, bw) = (rc.left + px(16), rc.right - px(10), px(PLAYER_ROW), px(PLAYER_BUTTON));
    // Spotify's green on its own session, the muted note on another app's.
    let note = RECT { left, top: y, right: left + px(16), bottom: y + h };
    cv.draw_glyph('\u{E8D6}', &note, FontId::Icon, if st.spotify { rgb(0x1D, 0xB9, 0x54) } else { t.muted });
    let glyphs = ['\u{E892}', if st.playing { '\u{E769}' } else { '\u{E768}' }, '\u{E893}'];
    let enabled = [st.can_previous, st.can_toggle, st.can_next];
    let mut buttons = [RECT::default(); 3];
    for i in 0..3 {
        let k = i as i32;
        let b = RECT { left: right - (3 - k) * bw, top: y + (h - bw) / 2, right: right - (2 - k) * bw, bottom: y + (h - bw) / 2 + bw };
        if i == 1 && enabled[i] {
            cv.fill_round_rect(&b, bw / 2, t.raise, t.line);
        }
        let font = if i == 1 { FontId::Icon } else { FontId::IconSmall };
        cv.draw_glyph(glyphs[i], &b, font, if enabled[i] { t.ink } else { blend(t.muted, t.sidebar, 0.5) });
        buttons[i] = if enabled[i] { b } else { RECT::default() };
    }
    out.previous_rc = buttons[0];
    out.toggle_rc = buttons[1];
    out.next_rc = buttons[2];
    let (tl, tr) = (note.right + px(8), right - 3 * bw - px(6));
    let title = if !st.title.is_empty() {
        st.title.as_str()
    } else if st.spotify {
        "Spotify"
    } else {
        "Nothing playing"
    };
    let mut tt = RECT { left: tl, top: y + px(1), right: tr, bottom: y + px(19) };
    let mut a = RECT { left: tl, top: y + px(19), right: tr, bottom: y + h - px(1) };
    cv.draw_text(title, &mut tt, FontId::CaptionSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    if !st.artist.is_empty() {
        cv.draw_text(&st.artist, &mut a, FontId::Caption2, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    }
    let mut bottom = y + h;
    if st.has_volume {
        volume_paint(cv, &st, left, right, bottom, out);
        bottom += px(VOLUME_ROW);
    }
    out.player_rc = RECT { left: rc.left, top: y, right: rc.right, bottom };
    bottom + px(2)
}

/// True when the click was on one of the player's buttons (C `screen_projects_player_click`).
pub fn player_click(pane: Option<&Pane>, f: &FooterRects, pt: POINT) -> bool {
    let command = if inside(&f.previous_rc, pt) {
        MediaCommand::Previous
    } else if inside(&f.toggle_rc, pt) {
        MediaCommand::Toggle
    } else if inside(&f.next_rc, pt) {
        MediaCommand::Next
    } else if inside(&f.mute_rc, pt) {
        MediaCommand::Mute
    } else {
        return false;
    };
    media_command(command);
    if let Some(p) = pane {
        p.footer_changed();
    }
    true
}

fn player_volume_at(pane: Option<&Pane>, f: &FooterRects, x: i32) {
    if f.track_right <= f.track_left {
        return;
    }
    media_set_volume((x - f.track_left) as f32 / (f.track_right - f.track_left) as f32);
    if let Some(p) = pane {
        p.footer_changed();
    }
}

/// A press on the slider sets the level there and starts a drag (C `screen_projects_player_press`).
pub fn player_press(pane: Option<&Pane>, f: &FooterRects, pt: POINT) -> bool {
    if !inside(&f.volume_rc, pt) {
        return false;
    }
    player_volume_at(pane, f, pt.x);
    true
}

/// C `screen_projects_player_drag`.
pub fn player_drag(pane: Option<&Pane>, f: &FooterRects, pt: POINT) {
    player_volume_at(pane, f, pt.x);
}

/// C `screen_projects_player_wheel`.
pub fn player_wheel(pane: Option<&Pane>, f: &FooterRects, pt: POINT, delta: i32) -> bool {
    if !inside(&f.player_rc, pt) {
        return false;
    }
    let st = media_state();
    if !st.has_volume {
        return false;
    }
    // From the level shown, rounded to the step, so a few notches land on 50% and not 47%.
    let mut level = (st.volume * 100.0 + 0.5) as i32 + VOLUME_STEP * delta / WHEEL_DELTA as i32;
    level = (level + if level >= 0 { VOLUME_STEP / 2 } else { 0 }) / VOLUME_STEP * VOLUME_STEP;
    media_set_volume(level as f32 / 100.0);
    if let Some(p) = pane {
        p.footer_changed();
    }
    true
}

/// The foot's height at a width: the player, the buttons' row under a rule, with the version on a line of its own
/// when narrow (C `screen_projects_sidebar_footer_height`).
pub fn sidebar_footer_height(width: i32) -> i32 {
    (if width < px(250) { px(22) } else { 0 }) + player_height() + px(6) + 1 + px(8) + px(FOOT_BUTTON) + px(8)
}

/// Paints the foot and records where its parts are (C `screen_projects_sidebar_footer_paint`).
pub fn sidebar_footer_paint(cv: &mut Canvas, rc: &RECT, out: &mut FooterRects, select_on: bool) {
    let t = theme();
    cv.fill_rect(rc, t.sidebar);
    let top = player_paint(cv, rc, out) + px(6);
    cv.draw_line(rc.left + px(10), top, rc.right - px(10), top, t.line);
    let mut y = top + 1 + px(8);
    let h = px(FOOT_BUTTON);
    let stacked = rc.right - rc.left < px(250);
    if stacked {
        y += px(22);
    }
    let (left, right) = (rc.left + px(16), rc.right - px(10));
    let (version, update) = updater_label();
    let sel = "\u{2611} Select";
    let sw = text_width(sel, FontId::Footnote);
    let vw = text_width(&version, FontId::Caption2);
    let c = RECT { left: right - h, top: y, right, bottom: y + h };
    let g = RECT { left: c.left - px(6) - h, top: y, right: c.left - px(6), bottom: y + h };
    let ssh = if project_ssh_offered() { RECT { left: g.left - px(6) - h, top: y, right: g.left - px(6), bottom: y + h } } else { RECT::default() };
    let buttons_left = if is_empty(&ssh) { g.left } else { ssh.left };
    let mut a = RECT { left, top: y, right: left + sw, bottom: y + h };
    // The version sits between ☑ Select and the buttons, and gives way when the sidebar is too narrow for it.
    let mid = (a.right + buttons_left) / 2;
    let mut v = RECT { left: mid - vw / 2, top: y, right: mid + vw / 2 + 1, bottom: y + h };
    cv.draw_text(sel, &mut a.clone(), FontId::Footnote, if select_on { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    out.version_rc = RECT::default();
    if stacked {
        v = RECT { left, top: y - px(22), right, bottom: y - px(2) };
    }
    if stacked || v.left > a.right + px(6) {
        let laid = v;
        cv.draw_text(&version, &mut v, FontId::Caption2, if update { t.accent } else { t.tertiary }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        out.version_rc = RECT { left: laid.left - px(4), right: laid.right + px(4), ..laid };
    }
    let mut gear = g;
    cv.fill_round_rect(&g, px(7), t.raise, t.line);
    cv.draw_text("\u{2699}", &mut gear, FontId::Emoji, t.ink, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    cv.fill_round_rect(&c, px(7), t.raise, t.line);
    cv.draw_glyph(FOOT_SIGN_OUT_GLYPH, &c, FontId::IconSmall, t.ink);
    a.left -= px(4);
    a.right += px(4);
    out.select_rc = a;
    out.ssh_rc = ssh;
    out.settings_rc = g;
    out.signout_rc = c;
}

fn sign_out() {
    let message = "The device token and the saved conversations are removed from this computer. Revoke the token itself in web Settings.";
    if !app::confirm("Sign out of this dashboard?", message, Some("Sign out"), true) {
        return;
    }
    store::forget();
}

/// The strip's own actions, the same on both screens. True when handled (C `screen_projects_sidebar_common_action`).
pub fn sidebar_common_action(pane: Option<&Pane>, action: i32) -> bool {
    match action {
        ACT_SSH => {
            if project_ssh_offered() {
                app::show_detail(screens::open(ScreenKind::SshServers));
            }
        }
        ACT_MAIL => {
            if mail_inbox_offered() {
                // TODO(wave3): screens::mail (`mail_screen_new`).
                app::show_detail(placeholder(ScreenKind::Mail, Some("mail")));
            } else if mail_settings_offered() {
                // TODO(wave3): screens::mail (`mail_settings_screen_new`).
                app::show_detail(placeholder(ScreenKind::Mail, Some("mail-settings")));
            }
        }
        ACT_STATUS => app::show_detail(screens::status::new()),
        ACT_DASHBOARD => app::show_detail(screens::dashboard::new()),
        // TODO(wave3): screens::web_app (`web_app_screen_new(WEB_APP_WHATSAPP)`).
        ACT_WHATSAPP => app::show_detail(placeholder(ScreenKind::WebApp, Some("whatsapp"))),
        ACT_FINDINGS => {
            if ssh_approvals::offered() {
                app::show_detail(screens::findings::new());
            }
        }
        // Settings take the sidebar's place, as the dashboard's settings page has a sidebar of its own.
        ACT_SETTINGS => {
            if let Some(pane) = pane {
                pane.push(screens::open(ScreenKind::Settings));
            }
        }
        ACT_SIGN_OUT => sign_out(),
        _ => return false,
    }
    true
}

/// The foot's clicks both screens share, after the player's: the version's menu and the three buttons; true when
/// one was hit.
pub(crate) fn footer_click_common(pane: Option<&Pane>, f: &FooterRects, pt: POINT) -> bool {
    if inside(&f.version_rc, pt) {
        if let Some(p) = pane {
            updater_menu(p, pt);
        }
        return true;
    }
    for (rc, action) in [(f.ssh_rc, ACT_SSH), (f.settings_rc, ACT_SETTINGS), (f.signout_rc, ACT_SIGN_OUT)] {
        if inside(&rc, pt) {
            sidebar_common_action(pane, action);
            return true;
        }
    }
    false
}

pub(crate) fn rect_contains(r: &RECT, pt: POINT) -> bool {
    inside(r, pt)
}
