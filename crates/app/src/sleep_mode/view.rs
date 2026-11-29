//! Port of app/sleep_view.c: the sleep wall's dark drawing surface. It borrows the wall and has no controls or actions.

use crate::canvas::{Canvas, font_height, text_width};
use crate::theme::{Color, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, FontId, px, rgb};
use briareus_core::highlight::{CodeKind, CodeLexer, code_language_of};
use briareus_core::repo::repo_lines;
use briareus_core::sleep::{SleepPane, SleepWall};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

fn ink(replay: bool) -> Color {
    if replay { rgb(120, 126, 138) } else { rgb(220, 224, 232) }
}

/// Matches the existing Files tab's dark syntax palette, independent of the app's light mode.
fn syntax(kind: CodeKind, replay: bool) -> Color {
    if replay {
        return ink(true);
    }
    match kind {
        CodeKind::Keyword => rgb(0xCC, 0x78, 0x32),
        CodeKind::String => rgb(0x6A, 0x87, 0x59),
        CodeKind::Comment => rgb(0x80, 0x80, 0x80),
        CodeKind::Number => rgb(0x68, 0x97, 0xBB),
        CodeKind::Type => rgb(0xE8, 0xBF, 0x6A),
        CodeKind::Variable => rgb(0x98, 0x76, 0xAA),
        CodeKind::Plain => ink(false),
    }
}

fn label(cv: &mut Canvas, text: Option<&str>, rc: RECT, font: FontId, color: Color) {
    let mut r = rc;
    cv.draw_text(text.unwrap_or(""), &mut r, font, color, DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
}

fn code(cv: &mut Canvas, p: &SleepPane, rc: RECT) {
    let Some(content) = p.content.as_deref() else {
        let text = if p.path.is_none() {
            "Waiting for a file…"
        } else if !p.loaded {
            "Reading file…"
        } else {
            "File unavailable"
        };
        label(cv, Some(text), rc, FontId::MonoSmall, ink(true));
        return;
    };
    let bytes = content.as_bytes();
    let lines = repo_lines(content);
    let count = lines.len();
    let mut last = 0;
    while last + 1 < count && lines[last + 1].start < p.typed {
        last += 1;
    }
    let height = font_height(FontId::MonoSmall).max(1);
    let rows = ((rc.bottom - rc.top) / height).max(0) as usize;
    let start = (last + 1).saturating_sub(rows);
    let path = p.path.as_deref().unwrap_or("");
    let mut lexer = CodeLexer::new(Some(code_language_of(path)));
    cv.clip(&rc);
    for (i, l) in lines.iter().enumerate().take(last + 1) {
        let line = &bytes[l.start..l.start + l.len];
        let tokens = lexer.line(line);
        if i < start {
            continue;
        }
        let mut text = rc;
        text.top += (i - start) as i32 * height;
        text.bottom = text.top + height;
        let number = format!("{:>3}  ", i + 1);
        label(cv, Some(&number), text, FontId::MonoSmall, ink(true));
        text.left += text_width(&number, FontId::MonoSmall);
        let visible = p.typed.saturating_sub(l.start);
        for token in tokens {
            if token.start >= visible {
                break;
            }
            let len = token.len.min(visible - token.start);
            let part = String::from_utf8_lossy(&line[token.start..token.start + len]);
            label(cv, Some(&part), text, FontId::MonoSmall, syntax(token.kind, p.replay));
            text.left += text_width(&part, FontId::MonoSmall);
        }
    }
    cv.unclip();
}

fn pane(cv: &mut Canvas, p: &SleepPane, mut rc: RECT) {
    cv.fill_rect(&rc, rgb(17, 20, 27));
    rc.left += px(16);
    rc.right -= px(16);
    rc.top += px(12);
    rc.bottom -= px(12);
    let session = p.session.as_ref();
    let mut line = rc;
    label(cv, session.map(|s| s.display_title()), line, FontId::Headline, ink(p.replay));
    line.top += px(30);
    let branch = session.map_or("default branch", |s| s.raw.get("branch").str_or("default branch"));
    let place = format!(
        "{} · {} · {}{}",
        session.and_then(|s| s.repo()).unwrap_or(""),
        branch,
        session.map_or("", |s| s.status()),
        if p.replay { " · Replay" } else { "" }
    );
    label(cv, Some(&place), line, FontId::Caption, ink(true));
    line.top += px(25);
    let file = format!("{} {}", if p.writes { "Editing" } else { "Reading" }, p.path.as_deref().unwrap_or(""));
    label(cv, Some(&file), line, FontId::MonoCaption2, ink(p.replay));
    let mut source = rc;
    source.top = line.top + px(25);
    source.bottom -= px(27);
    if source.bottom > source.top {
        code(cv, p, source);
    }
    line.top = rc.bottom - px(20);
    label(cv, p.command.as_deref(), line, FontId::MonoSmall, ink(p.replay));
}

/// Draws the wall; the whole picture comes from `wall`, so a paint never changes it.
fn draw(cv: &mut Canvas, rc: RECT, wall: &SleepWall) {
    cv.fill_rect(&rc, rgb(9, 11, 16));
    let header = RECT { left: px(24), top: px(18), right: rc.right - px(24), bottom: px(54) };
    let shown = wall.panes.iter().filter(|p| p.session.is_some());
    let count = shown.clone().count() as i32;
    let replay = shown.clone().any(|p| p.replay);
    let title = if replay {
        "Recent sessions · Replay"
    } else if count > 0 {
        "Session activity"
    } else {
        "Session activity · Quiet"
    };
    label(cv, Some(title), header, FontId::Title3, ink(false));
    let hint = RECT { left: px(24), top: rc.bottom - px(30), right: rc.right - px(24), bottom: rc.bottom };
    label(cv, Some("Key, click or scroll to wake · Files show last pushed content"), hint, FontId::Caption, ink(true));
    let columns = if rc.right >= px(850) && count > 1 { 2 } else { 1 };
    let rows = ((count + columns - 1) / columns).max(1);
    let ticker = px(90);
    let top = px(65);
    let bottom = rc.bottom - px(42) - ticker;
    let w = (rc.right - px(36)) / columns;
    let h = (bottom - top) / rows;
    for (index, p) in shown.enumerate() {
        let index = index as i32;
        let x = px(18) + index % columns * w;
        let y = top + index / columns * h;
        let bx = RECT { left: x, top: y, right: x + w - px(8), bottom: y + h - px(8) };
        if h > px(100) {
            pane(cv, p, bx);
        }
    }
    if count == 0 {
        let empty = RECT { left: px(24), top: px(90), right: rc.right - px(24), bottom };
        label(cv, Some("No recent activity to show"), empty, FontId::Body, ink(true));
    }
    cv.clip(&rc);
    let commands = wall.ticker.len();
    let start = commands.saturating_sub(3);
    for (i, c) in wall.ticker.iter().enumerate().skip(start) {
        let line = RECT {
            left: px(24),
            top: bottom + (i - start) as i32 * px(25),
            right: rc.right - px(24),
            bottom: rc.bottom - px(36),
        };
        let text = format!("{}{}  ›  {}", if c.replay { "Replay · " } else { "" }, c.project, c.text);
        label(cv, Some(&text), line, FontId::MonoSmall, ink(c.replay));
    }
    cv.unclip();
}

/// Paints `hwnd` (in its WM_PAINT) with `wall` (`sleep_paint`).
pub fn paint(hwnd: HWND, wall: &SleepWall) {
    let mut ps = PAINTSTRUCT::default();
    let mut rc = RECT::default();
    // SAFETY: the window's own paint cycle; BeginPaint is paired with EndPaint below.
    let dc = unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        let _ = GetClientRect(hwnd, &mut rc);
        dc
    };
    if let Some(mut cv) = Canvas::begin_dc(dc, &rc) {
        draw(&mut cv, rc, wall);
        cv.end_dc();
    }
    // SAFETY: ends the paint begun above.
    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}
