//! Port of app/screen_projects_toolbar.c: the strip above the list (＋ New session, WhatsApp, Mail, ◉ Status,
//! 📊 Dashboard and ⚑ Findings with their badges), the media player and volume above the foot, the foot itself, and
//! the actions both sidebar screens share.

use super::internal::*;
use crate::app;
use crate::canvas::{Canvas, text_width};
use crate::doc::{Doc, Item, Paint};
use crate::pane::Pane;
use crate::screens;
use crate::sidebar_footer_controls::{FOOT_SETTINGS_GLYPH, FOOT_SIGN_OUT_GLYPH, FooterRects};
use crate::sidebar_kit::{draw_hairline, paint_accent_pill, paint_icon_button_plate, paint_slider};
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
    if d.wide {
        // ＋ New session: the accent pill.
        paint_accent_pill(cv, rc, &d.text, hovered);
        return;
    }
    paint_icon_button_plate(cv, rc, d.active, hovered);
    match d.mark {
        StripMark::WhatsApp => paint_whatsapp_mark(cv, rc),
        StripMark::Mail => paint_mail_mark(cv, rc),
        StripMark::None => {
            let mut r = *rc;
            cv.draw_text(&d.text, &mut r, FontId::EmojiLarge, if d.active { t.accent } else { t.ink }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
    }
    if d.badge > 0 {
        // `absolute -right-1.5 -top-1.5 min-w-4 rounded-full bg-accent px-1 text-[10px] font-semibold leading-4`
        let n = d.badge.to_string();
        let tw = (text_width(&n, FontId::TinySemibold) + px(8)).max(px(16));
        let mut b = RECT { left: rc.right + px(5) - tw, top: rc.top - px(5), right: rc.right + px(5), bottom: rc.top - px(5) + px(16) };
        // Ringed in the sidebar's colour, so it stands off the plate it overlaps.
        cv.fill_round_rect(&b, px(8), t.accent, t.sidebar);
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
    let (y, h, gap) = (doc.y, px(STRIP_H), px(STRIP_GAP));
    let mail = mail_inbox_offered() || mail_settings_offered();
    let slack = screens::slack_inbox::offered();
    let findings = screens::findings::offered();
    let icons = STRIP_ICONS + i32::from(mail) + i32::from(slack) + i32::from(findings);
    // Squares as tall as the strip, narrowing (down to ICON_MIN_W) before ＋ New session gets too narrow for its label.
    let iw = ((w - px(NEW_MIN_W) - gap * icons) / icons).clamp(px(ICON_MIN_W), h);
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
    // Too narrow for its label (a slim sidebar with every icon on show), the pill shows ＋ alone, not "＋…".
    let label = "\u{FF0B} New session";
    let fits = text_width(label, FontId::BodySemibold) + px(16) <= nr.right - nr.left;
    let (text, tip) = if fits { (label, None) } else { ("\u{FF0B}", Some("New session")) };
    strip_button(doc, &nr, button(text, true, 0, false, StripMark::None), ACT_NEW, tip);
    let mut x = w - icons_w;
    let at = |x: i32| RECT { left: x, top: y, right: x + iw, bottom: y + h };
    let whatsapp = is("whatsapp") || is("whatsapp-inbox");
    strip_button(doc, &at(x), button("", false, 0, whatsapp, StripMark::WhatsApp), ACT_WHATSAPP, None);
    x += iw + gap;
    if mail {
        let on = is("mail") || is("mail-settings") || selected.is_some_and(|s| s.starts_with("mail-settings:"));
        strip_button(doc, &at(x), button("", false, 0, on, StripMark::Mail), ACT_MAIL, Some("Mail"));
        x += iw + gap;
    }
    if slack {
        strip_button(doc, &at(x), button("💬", false, 0, is("slack"), StripMark::None), ACT_SLACK, Some("Slack"));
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
    doc.space(px(STRIP_BELOW));
    let (last, bottom) = (doc.items.len(), doc.y);
    doc.pin(last, bottom);
}

fn player_height() -> i32 {
    let st = media_state();
    if !st.available {
        return 0;
    }
    px(6) + 1 + px(10) + px(PLAYER_ROW) + if st.has_volume { px(VOLUME_ROW) } else { 0 } + px(2)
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

/// The volume row under the player: the speaker (mute) under the art tile, the accent slider with its round thumb,
/// and the level in percent at the right.
fn volume_paint(cv: &mut Canvas, st: &MediaState, left: i32, right: i32, y: i32, out: &mut FooterRects) {
    let t = theme();
    let h = px(VOLUME_ROW);
    let m = RECT { left, top: y, right: left + px(PLAYER_ART), bottom: y + h };
    cv.draw_glyph(volume_glyph(st), &m, FontId::IconLarge, if st.muted { t.muted } else { t.ink });
    out.mute_rc = m;
    let pct = format!("{}%", (st.volume * 100.0 + 0.5) as i32);
    let pw = px(40);
    let mut tr_rc = RECT { left: right - pw, top: y, right, bottom: y + h };
    cv.draw_text(&pct, &mut tr_rc, FontId::Footnote, t.muted, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
    let knob = px(7);
    let (tl, tr) = (m.right + px(4) + knob, right - pw - px(6) - knob);
    if tr - tl < px(24) {
        out.volume_rc = RECT::default();
        return;
    }
    let (level, thumb) = if st.muted { (blend(t.muted, t.sidebar, 0.6), t.muted) } else { (t.accent, t.accent) };
    paint_slider(cv, &RECT { left: tl, top: y, right: tr, bottom: y + h }, st.volume, level, thumb);
    out.track_left = tl;
    out.track_right = tr;
    out.volume_rc = RECT { left: tl - knob, top: y, right: tr + knob, bottom: y + h };
}

/// Paints the player when a media session is open; returns where the foot goes on. A media card: the art tile (the
/// session gives no artwork, so a note on the raise colour, Spotify's green on its own session), the title over the
/// artist, and ⏮ ⏯ ⏭ at the right; the volume row under it.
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
    draw_hairline(cv, rc.left + px(10), rc.right - px(10), y);
    y += 1 + px(10);
    let (left, right, h, bw) = (rc.left + px(14), rc.right - px(12), px(PLAYER_ROW), px(PLAYER_BUTTON));
    let art_top = y + (h - px(PLAYER_ART)) / 2;
    let art = RECT { left, top: art_top, right: left + px(PLAYER_ART), bottom: art_top + px(PLAYER_ART) };
    cv.fill_round_rect(&art, px(6), t.raise, t.raise);
    cv.draw_glyph('\u{E8D6}', &art, FontId::IconLarge, if st.spotify { rgb(0x1D, 0xB9, 0x54) } else { t.accent });
    let glyphs = ['\u{E892}', if st.playing { '\u{E769}' } else { '\u{E768}' }, '\u{E893}'];
    let enabled = [st.can_previous, st.can_toggle, st.can_next];
    let mut buttons = [RECT::default(); 3];
    for i in 0..3 {
        let k = i as i32;
        let b = RECT { left: right - (3 - k) * bw, top: y + (h - bw) / 2, right: right - (2 - k) * bw, bottom: y + (h - bw) / 2 + bw };
        let font = if i == 1 { FontId::IconLarge } else { FontId::Icon };
        cv.draw_glyph(glyphs[i], &b, font, if enabled[i] { t.ink } else { blend(t.muted, t.sidebar, 0.5) });
        buttons[i] = if enabled[i] { b } else { RECT::default() };
    }
    out.previous_rc = buttons[0];
    out.toggle_rc = buttons[1];
    out.next_rc = buttons[2];
    let (tl, tr) = (art.right + px(10), right - 3 * bw - px(6));
    let title = if !st.title.is_empty() {
        st.title.as_str()
    } else if st.spotify {
        "Spotify"
    } else {
        "Nothing playing"
    };
    let mid = y + h / 2;
    let mut tt = RECT { left: tl, top: mid - px(20), right: tr, bottom: mid };
    let mut a = RECT { left: tl, top: mid, right: tr, bottom: mid + px(19) };
    cv.draw_text(title, &mut tt, FontId::SubheadlineSemibold, t.ink, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
    if !st.artist.is_empty() {
        cv.draw_text(&st.artist, &mut a, FontId::Footnote, t.muted, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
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

/// Paints the foot and records where its parts are (C `screen_projects_sidebar_footer_paint`): ☑ Select and the
/// version at the left, then the SSH servers and Sign out buttons, and ⚙ Settings alone in the bottom-right corner.
/// The buttons are ghosts (a muted glyph, no plate) until hovered or focused; the native buttons laid over these
/// rectangles draw that (sidebar_footer_controls.rs), and this underlay matches them.
pub fn sidebar_footer_paint(cv: &mut Canvas, rc: &RECT, out: &mut FooterRects, select_on: bool, offer_select: bool) {
    let t = theme();
    cv.fill_rect(rc, t.sidebar);
    let top = player_paint(cv, rc, out) + px(6);
    draw_hairline(cv, rc.left + px(10), rc.right - px(10), top);
    let mut y = top + 1 + px(8);
    let h = px(FOOT_BUTTON);
    let stacked = rc.right - rc.left < px(250);
    if stacked {
        y += px(22);
    }
    let (left, right) = (rc.left + px(16), rc.right - px(10));
    let (version, update) = updater_label();
    let sel = "\u{2611} Select";
    let sw = if offer_select { text_width(sel, FontId::Footnote) } else { 0 };
    let vw = text_width(&version, FontId::Caption2);
    let g = RECT { left: right - h, top: y, right, bottom: y + h };
    let c = RECT { left: g.left - px(4) - h, top: y, right: g.left - px(4), bottom: y + h };
    let ssh = if screens::ssh_servers::offered() { RECT { left: c.left - px(4) - h, top: y, right: c.left - px(4), bottom: y + h } } else { RECT::default() };
    let buttons_left = if is_empty(&ssh) { c.left } else { ssh.left };
    let mut a = RECT { left, top: y, right: left + sw, bottom: y + h };
    // The version sits between ☑ Select and the buttons, and gives way when the sidebar is too narrow for it.
    let mid = (a.right + buttons_left) / 2;
    let mut v = RECT { left: mid - vw / 2, top: y, right: mid + vw / 2 + 1, bottom: y + h };
    if offer_select {
        cv.draw_text(sel, &mut a.clone(), FontId::Footnote, if select_on { t.ink } else { t.muted }, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
    }
    out.version_rc = RECT::default();
    if stacked {
        v = RECT { left, top: y - px(22), right, bottom: y - px(2) };
    }
    if stacked || v.left > a.right + px(6) {
        let laid = v;
        cv.draw_text(&version, &mut v, FontId::Caption2, if update { t.accent } else { t.tertiary }, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        out.version_rc = RECT { left: laid.left - px(4), right: laid.right + px(4), ..laid };
    }
    cv.draw_glyph(FOOT_SETTINGS_GLYPH, &g, FontId::IconLarge, t.muted);
    cv.draw_glyph(FOOT_SIGN_OUT_GLYPH, &c, FontId::Icon, t.muted);
    a.left -= px(4);
    a.right += px(4);
    out.select_rc = if offer_select { a } else { RECT::default() };
    out.ssh_rc = ssh;
    out.settings_rc = g;
    out.signout_rc = c;
}

pub(crate) fn sign_out() {
    let message = if store::supports("revoke_token") {
        "The device token will be revoked on the server. The token and saved conversations will be removed from this computer."
    } else {
        "The device token and the saved conversations are removed from this computer. Ask your server admin to revoke it."
    };
    if !app::confirm("Sign out of this dashboard?", message, Some("Sign out"), true) {
        return;
    }
    if store::supports("revoke_token") {
        store::revoke_token();
    }
    store::forget(None);
}

/// The strip's own actions, the same on both screens. True when handled (C `screen_projects_sidebar_common_action`).
pub fn sidebar_common_action(pane: Option<&Pane>, action: i32) -> bool {
    match action {
        ACT_SSH => {
            if screens::ssh_servers::offered() {
                app::show_detail(screens::ssh_servers::new());
            }
        }
        ACT_MAIL => {
            if mail_inbox_offered() {
                app::show_detail(screens::mail_inbox::new());
            } else if mail_settings_offered() {
                app::show_detail(screens::mail::mail_settings_screen_new());
            }
        }
        ACT_SLACK => {
            if screens::slack_inbox::offered() {
                app::show_detail(screens::slack_inbox::new());
            }
        }
        ACT_STATUS => app::show_detail(screens::status::new()),
        ACT_DASHBOARD => app::show_detail(screens::dashboard::new()),
        ACT_WHATSAPP => {
            if store::supports("whatsapp_accounts") {
                app::show_detail(screens::whatsapp::new());
            } else {
                app::show_detail(screens::web_app::new(screens::web_app::WebApp::WhatsApp));
            }
        }
        ACT_FINDINGS => {
            if screens::findings::offered() {
                app::show_detail(screens::findings::new());
            }
        }
        // Settings take the sidebar's place, as the dashboard's settings page has a sidebar of its own.
        ACT_SETTINGS => {
            if let Some(pane) = pane {
                pane.push(screens::settings::new());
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
