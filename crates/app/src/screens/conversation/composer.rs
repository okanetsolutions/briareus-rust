//! Port of app/screen_conversation_composer.c: the composer's text, sending, the voice note's text, and the saved
//! prompts. The native EDIT control and its subclass are shared with the new session screen, whose C copy
//! (screen_new_session_footer.c) differs only in its hooks.

use super::{ConversationScreen, TIMER_VOICE};
use crate::app;
use crate::attach_list::AttachList;
use crate::saved_prompts::{PromptOwner, PromptPicker};
use crate::screens::{Cx, Screen, WeakScreen};
use crate::theme::{FontId, font, theme_apply_control};
use crate::voice::VoiceState;
use briareus_core::json::Json;
use briareus_core::saved_prompt::saved_prompt_insert;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_SHIFT};
use windows::Win32::UI::Shell::{DefSubclassProc, DragAcceptFiles, HDROP, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GetParent, GetWindowTextLengthW, GetWindowTextW, HMENU, IsWindow,
    KillTimer, SendMessageW, SetTimer, SetWindowTextW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CHAR, WM_DROPFILES, WM_KEYDOWN,
    WM_KILLFOCUS, WM_NCDESTROY, WM_PASTE, WM_SETFOCUS, WM_SETFONT, WS_CHILD,
};
use windows::core::{PCWSTR, w};

pub(crate) const EM_SETSEL: u32 = 0x00B1;
pub(crate) const EM_GETSEL: u32 = 0x00B0;
pub(crate) const EM_GETLINECOUNT: u32 = 0x00BA;
const EM_SETCUEBANNER: u32 = 0x1501;
pub(crate) const EN_CHANGE: u32 = 0x0300;

/// What a composer's subclass reaches: its screen, by these functions, and the screen's files.
pub(crate) struct ComposerHooks {
    pub screen: WeakScreen,
    pub files: AttachList,
    /// Enter without Shift or Ctrl.
    pub enter: fn(&mut dyn Screen, &Cx),
    /// The control gained (true) or lost the focus.
    pub focus: fn(&mut dyn Screen, &Cx, bool),
}

fn key_down(vk: u16) -> bool {
    // SAFETY: plain query.
    (unsafe { GetKeyState(vk as i32) } as u16 & 0x8000) != 0
}

/// The subclass (C `screen_conversation_composer_proc`, `screen_new_session_composer_proc`).
unsafe extern "system" fn composer_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM, id: usize, data: usize) -> LRESULT {
    // SAFETY: `data` is the boxed hooks `create` leaked for this window, freed at WM_NCDESTROY below.
    let hooks = unsafe { &*(data as *const ComposerHooks) };
    let plain = !key_down(VK_SHIFT.0) && !key_down(VK_CONTROL.0);
    if msg == WM_KEYDOWN && wp.0 == VK_RETURN.0 as usize && plain {
        if let Some(s) = hooks.screen.upgrade() {
            let enter = hooks.enter;
            s.call(enter);
        }
        return LRESULT(0);
    }
    if msg == WM_CHAR && wp.0 == VK_RETURN.0 as usize && plain {
        return LRESULT(0);
    }
    if msg == WM_KEYDOWN && wp.0 == VK_ESCAPE.0 as usize {
        // SAFETY: the control and its parent are this thread's windows.
        unsafe {
            let parent = GetParent(hwnd).ok();
            let _ = SetFocus(parent);
        }
        return LRESULT(0);
    }
    // Ctrl+V and Shift+Insert both reach the control as WM_PASTE; a file or image becomes an attachment, text pastes as
    // ever.
    if msg == WM_PASTE && hooks.files.paste() {
        return LRESULT(0);
    }
    if msg == WM_DROPFILES {
        hooks.files.drop_files(HDROP(wp.0 as *mut _));
        return LRESULT(0);
    }
    if (msg == WM_SETFOCUS || msg == WM_KILLFOCUS)
        && let Some(s) = hooks.screen.upgrade()
    {
        let focus = hooks.focus;
        let gained = msg == WM_SETFOCUS;
        s.call(move |s, cx| focus(s, cx, gained));
    }
    if msg == WM_NCDESTROY {
        // SAFETY: removes this subclass and frees the hooks it was given, once.
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(composer_proc), id);
            drop(Box::from_raw(data as *mut ComposerHooks));
            return DefSubclassProc(hwnd, msg, wp, lp);
        }
    }
    // SAFETY: the default handling of a subclassed window.
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

/// Makes the composer: a multi-line EDIT with a cue, files dropped on it taken as attachments.
pub(crate) fn create(parent: HWND, id: i32, cue: &str, hooks: ComposerHooks) -> Option<HWND> {
    let cue: Vec<u16> = cue.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a child of the pane's window; the hooks are freed by the subclass at WM_NCDESTROY.
    unsafe {
        let instance = GetModuleHandleW(None).ok().map(|m| m.into());
        let style = WS_CHILD | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!(""), style, 0, 0, 10, 10, Some(parent), Some(HMENU(id as usize as *mut _)), instance, None).ok()?;
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font(FontId::Body).0 as usize)), Some(LPARAM(1)));
        SendMessageW(hwnd, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.as_ptr() as isize)));
        let data = Box::into_raw(Box::new(hooks)) as usize;
        let _ = SetWindowSubclass(hwnd, Some(composer_proc), id as usize, data);
        theme_apply_control(hwnd);
        DragAcceptFiles(hwnd, true);
        Some(hwnd)
    }
}

/// Whether the control is still a window.
pub(crate) fn is_window(hwnd: Option<HWND>) -> bool {
    // SAFETY: plain query; a stale handle just answers false.
    hwnd.is_some_and(|h| unsafe { IsWindow(Some(h)) }.as_bool())
}

/// The control's text, LF line ends: edit controls carry CRLF, the server gets LF.
pub(crate) fn text(hwnd: Option<HWND>) -> String {
    let Some(hwnd) = hwnd else { return String::new() };
    // SAFETY: the buffer is sized as the control reports.
    unsafe {
        let n = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        String::from_utf16_lossy(&buf[..got]).replace("\r\n", "\n")
    }
}

/// Sets the text and puts the caret at its end.
pub(crate) fn set_text(hwnd: Option<HWND>, text: &str) {
    let Some(hwnd) = hwnd else { return };
    let crlf = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let wide: Vec<u16> = crlf.encode_utf16().chain(Some(0)).collect();
    let len = wide.len() - 1;
    // SAFETY: the string outlives the calls.
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(len)), Some(LPARAM(len as isize)));
    }
}

/// The selection as (first, last) UTF-16 offsets.
pub(crate) fn selection(hwnd: Option<HWND>) -> (u32, u32) {
    let Some(hwnd) = hwnd else { return (0, 0) };
    let (mut first, mut last) = (0u32, 0u32);
    // SAFETY: EM_GETSEL writes the two offsets.
    unsafe {
        SendMessageW(hwnd, EM_GETSEL, Some(WPARAM(&mut first as *mut u32 as usize)), Some(LPARAM(&mut last as *mut u32 as isize)));
    }
    (first, last)
}

/// Sets the selection.
pub(crate) fn select(hwnd: Option<HWND>, first: usize, last: isize) {
    if let Some(hwnd) = hwnd {
        // SAFETY: plain message.
        unsafe {
            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(first)), Some(LPARAM(last)));
        }
    }
}

pub(crate) fn focus(hwnd: Option<HWND>) {
    if let Some(hwnd) = hwnd {
        // SAFETY: plain call on this thread's window.
        unsafe {
            let _ = SetFocus(Some(hwnd));
        }
    }
}

/// The composer's lines, for EN_CHANGE.
pub(crate) fn line_count(control: HWND) -> i32 {
    // SAFETY: plain message.
    unsafe { SendMessageW(control, EM_GETLINECOUNT, None, None).0 as i32 }
}

/// Appends a transcribed note to the draft, with a space unless it ends in one (C's voice_changed).
pub(crate) fn append_note(current: &str, note: &str, tabs: bool) -> String {
    let gap = match current.chars().last() {
        None => "",
        Some(' ') | Some('\n') => "",
        Some('\t') if tabs => "",
        _ => " ",
    };
    format!("{current}{gap}{note}")
}

pub(crate) fn set_voice_timer(cx: &Cx, recording: bool) {
    let Some(hwnd) = cx.hwnd() else { return };
    // SAFETY: a timer on the pane's own window.
    unsafe {
        if recording {
            SetTimer(Some(hwnd), TIMER_VOICE, 1000, None);
        } else {
            let _ = KillTimer(Some(hwnd), TIMER_VOICE);
        }
    }
}

impl ConversationScreen {
    pub fn composer_text(&self) -> String {
        text(self.composer)
    }

    pub fn set_composer_text(&mut self, cx: &Cx, text: &str) {
        set_text(self.composer, text);
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    pub fn composer_empty(&self) -> bool {
        self.composer_text().trim().is_empty()
    }

    /// C `screen_conversation_send_message`.
    pub fn send_message(&mut self, cx: &Cx) {
        if self.busy || self.uncertain || self.composer_empty() || !self.can_message() || self.files.uploading() {
            return;
        }
        let mut extra = Json::object();
        extra.set_str("text", Some(&self.composer_text()));
        if let Some(ids) = self.files.ids() {
            extra.set("attachments", ids);
        }
        self.mutate(cx, "message", Some(extra));
    }

    /// C `screen_conversation_voice_changed`.
    pub(crate) fn voice_changed(&mut self, cx: &Cx) {
        let Some(voice) = &self.voice else { return };
        let text = voice.take_text();
        let error = voice.take_error();
        let recording = voice.state() == VoiceState::Recording;
        if let Some(note) = text.filter(|t| !t.is_empty()) {
            let joined = append_note(&self.composer_text(), &note, true);
            self.set_composer_text(cx, &joined);
        }
        if let Some(error) = error {
            app::alert("Voice note", &error);
        }
        set_voice_timer(cx, recording);
        if let Some(p) = cx.pane() {
            p.footer_changed();
        }
    }

    /// The picker is bound to this conversation, project and connection; it only changes the draft
    /// (C `screen_conversation_can_compose`).
    pub fn can_compose(&self) -> bool {
        if self.session().status() == "closed" {
            return false;
        }
        self.can_message() || self.prompts().offered(self)
    }

    /// The picker; made with the screen.
    pub fn prompts(&self) -> PromptPicker {
        self.prompts.clone().expect("the picker is made with the screen")
    }

    pub(crate) fn prompts_init(&mut self, cx: &Cx) {
        let ss = self.session().clone();
        self.prompts = Some(PromptPicker::new(cx.screen(), as_owner, ss.repo(), ss.id()));
    }
}

/// The conversation as the picker's owner.
pub(crate) fn as_owner(s: &mut dyn Screen) -> Option<&mut dyn PromptOwner> {
    s.as_any_mut().downcast_mut::<ConversationScreen>().map(|s| s as &mut dyn PromptOwner)
}

impl PromptOwner for ConversationScreen {
    fn prompt_current(&self, repo: Option<&str>, identity: &str) -> bool {
        let ss = self.session();
        is_window(self.composer) && ss.id() == identity && ss.repo() == repo
    }
    fn prompt_draft(&self) -> String {
        self.composer_text()
    }
    fn prompt_insert(&mut self, body: &str) {
        let joined = saved_prompt_insert(Some(&self.composer_text()), Some(body));
        set_text(self.composer, &joined);
        if let Some(p) = self.me.upgrade().and_then(|s| s.pane()) {
            p.footer_changed();
        }
        focus(self.composer);
    }
}
