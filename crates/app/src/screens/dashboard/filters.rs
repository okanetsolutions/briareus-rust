//! Port of app/screen_dashboard_filters.c: the window and the six filters, their pickers and the query they make.

use super::breakdown::{activity_label, model_label, option_key};
use super::internal::{DashboardScreen, F_COUNT, FilterId, MENU_CAP, range_dialog, set_preference};
use crate::screens::Cx;
use briareus_core::json::Json;
use briareus_core::usage::{
    USAGE_CUSTOM, USAGE_PERIOD_COUNT, USAGE_PERIOD_LABELS, UsageRange, usage_range_last_week, usage_window_args,
    usage_window_set_period, usage_window_set_range,
};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_TOPALIGN, TRACK_POPUP_MENU_FLAGS, TrackPopupMenu,
};
use windows::core::{HSTRING, PCWSTR};

struct Filter {
    param: &'static str,
    plural: &'static str,
    options: &'static str,
    multi: bool,
}

const FILTERS: [Filter; F_COUNT] = [
    Filter { param: "project", plural: "projects", options: "projects", multi: true },
    Filter { param: "model", plural: "models", options: "models", multi: true },
    Filter { param: "activity", plural: "activities", options: "activities", multi: false },
    Filter { param: "provider", plural: "providers", options: "providers", multi: false },
    Filter { param: "account", plural: "accounts", options: "accounts", multi: false },
    Filter { param: "session", plural: "sessions", options: "sessions", multi: false },
];

fn filter(f: FilterId) -> &'static Filter {
    &FILTERS[f.index()]
}

/// One line of a popup menu: its command (0 for none), flags and text (None for a separator).
struct MenuLine {
    id: usize,
    flags: MENU_ITEM_FLAGS,
    text: Option<String>,
}

/// Shows a popup menu at `pt` and returns the command chosen, 0 for none.
fn track_menu(owner: Option<HWND>, lines: &[MenuLine], align: TRACK_POPUP_MENU_FLAGS, pt: POINT) -> i32 {
    // SAFETY: a popup menu made, tracked and destroyed here; the strings outlive the AppendMenuW calls.
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        for line in lines {
            let text = line.text.as_deref().map(HSTRING::from);
            let ptr = text.as_ref().map_or(PCWSTR::null(), |t| PCWSTR(t.as_ptr()));
            let _ = AppendMenuW(menu, line.flags, line.id, ptr);
        }
        let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | align | TPM_TOPALIGN, pt.x, pt.y, None, owner.unwrap_or_default(), None);
        let _ = DestroyMenu(menu);
        chosen.0
    }
}

/// Today in local time, "YYYY-MM-DD".
fn local_today() -> String {
    // SAFETY: a plain query.
    let st = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

impl DashboardScreen {
    // MARK: - Filters

    pub(crate) fn any_pick(&self) -> bool {
        self.picks.iter().any(|p| !p.is_empty())
    }

    pub(crate) fn is_picked(&self, f: FilterId, key: &str) -> bool {
        self.picks[f.index()].iter().any(|k| k == key)
    }

    pub(crate) fn picks_clear(&mut self, f: FilterId) {
        self.picks[f.index()].clear();
    }

    fn pick_add(&mut self, f: FilterId, key: &str) {
        self.picks[f.index()].push(key.to_string());
    }

    fn pick_remove(&mut self, f: FilterId, key: &str) {
        let picks = &mut self.picks[f.index()];
        if let Some(i) = picks.iter().position(|k| k == key) {
            picks.remove(i);
        }
    }

    /// A breakdown row's pick: the same one twice comes back out, so a row is a toggle.
    pub(crate) fn pick_only(&mut self, f: FilterId, key: &str) {
        let picks = &self.picks[f.index()];
        let same = picks.len() == 1 && picks[0] == key;
        self.picks_clear(f);
        if !same {
            self.pick_add(f, key);
        }
    }

    /// What a pick is called: whatever the payload calls it now, else its key.
    fn pick_label(&self, f: FilterId, key: &str) -> String {
        let options = self.options.as_ref().map_or(&Json::Null, |o| o.get(filter(f).options));
        if let Some(o) = options.items().iter().find(|o| option_key(o) == key) {
            return option_label(f, o);
        }
        if f == FilterId::Activity { activity_label(key).to_string() } else { key.to_string() }
    }

    pub(crate) fn picks_label(&self, f: FilterId) -> String {
        self.picks[f.index()].iter().map(|k| self.pick_label(f, k)).collect::<Vec<_>>().join(", ")
    }

    pub(crate) fn query_args(&self) -> Json {
        let mut args = usage_window_args(&self.window);
        for f in FilterId::ALL {
            let picks = &self.picks[f.index()];
            if picks.is_empty() {
                continue;
            }
            let spec = filter(f);
            if !spec.multi {
                args.set(spec.param, picks[0].as_str());
                continue;
            }
            args.set(spec.param, Json::Array(picks.iter().map(|p| Json::from(p.as_str())).collect()));
        }
        args
    }

    pub(crate) fn query_key(&self) -> String {
        self.query_args().serialize(true)
    }

    /// The payload drawn: only the one that answered the current window and picks.
    pub(crate) fn shown(&self) -> Option<&Json> {
        let data = self.data.as_ref()?;
        (self.data_key.as_deref() == Some(self.query_key().as_str())).then_some(data)
    }

    // MARK: - Screen

    pub(crate) fn filter_button_text(&self, f: FilterId) -> String {
        let n = self.picks[f.index()].len();
        let spec = filter(f);
        if n == 0 {
            return format!("All {} \u{25BE}", spec.plural);
        }
        if spec.multi && n > 1 {
            return format!("{n} {} \u{25BE}", spec.plural);
        }
        format!("{} \u{25BE}", self.picks_label(f))
    }

    pub(crate) fn pick_period(&mut self, cx: &Cx, pt: POINT) {
        let lines: Vec<MenuLine> = (0..USAGE_PERIOD_COUNT)
            .map(|i| MenuLine {
                id: 1 + i as usize,
                flags: MF_STRING | if i == self.window.period { MF_CHECKED } else { MENU_ITEM_FLAGS(0) },
                text: Some(USAGE_PERIOD_LABELS[i as usize].to_string()),
            })
            .collect();
        let chosen = track_menu(cx.hwnd(), &lines, TPM_RIGHTALIGN, pt);
        if chosen == USAGE_CUSTOM + 1 {
            let mut range = self.window.range.clone();
            if range.from.is_empty() {
                let Some(week) = usage_range_last_week(&local_today()) else { return };
                range = week;
            }
            let Some(hwnd) = cx.hwnd() else { return };
            if let Some(picked) = range_dialog(hwnd, &range) {
                self.apply_range(cx, Some(&picked));
            }
            return;
        }
        if !usage_window_set_period(&mut self.window, chosen - 1) {
            return;
        }
        set_preference(&self.window);
        self.repick(cx);
    }

    /// One picker's menu: All, then the window's options. The project and model pickers tick several; the others take
    /// one.
    pub(crate) fn pick_filter(&mut self, cx: &Cx, f: FilterId, pt: POINT) {
        let spec = filter(f);
        let options = self.options.as_ref().map_or(Json::Null, |o| o.get(spec.options).clone());
        let n = options.count();
        let listed = n.min(MENU_CAP);
        let mut lines = vec![MenuLine {
            id: 1,
            flags: MF_STRING | if self.picks[f.index()].is_empty() { MF_CHECKED } else { MENU_ITEM_FLAGS(0) },
            text: Some(format!("All {}", spec.plural)),
        }];
        if n > 0 {
            lines.push(MenuLine { id: 0, flags: MF_SEPARATOR, text: None });
        }
        for i in 0..listed {
            let o = options.at(i);
            let checked = if self.is_picked(f, option_key(o)) { MF_CHECKED } else { MENU_ITEM_FLAGS(0) };
            lines.push(MenuLine { id: 2 + i, flags: MF_STRING | checked, text: Some(option_label(f, o)) });
        }
        if listed < n {
            let more = format!("{} more {}; a shorter window lists them", n - listed, spec.plural);
            lines.push(MenuLine { id: 0, flags: MF_STRING | MF_GRAYED, text: Some(more) });
        }
        if n == 0 {
            lines.push(MenuLine { id: 0, flags: MF_STRING | MF_GRAYED, text: Some("No usage in this period".to_string()) });
        }
        let chosen = track_menu(cx.hwnd(), &lines, TPM_LEFTALIGN, pt);
        if chosen == 1 {
            if self.picks[f.index()].is_empty() {
                return;
            }
            self.picks_clear(f);
        } else if chosen >= 2 && ((chosen - 2) as usize) < listed {
            let key = option_key(options.at((chosen - 2) as usize)).to_string();
            if spec.multi {
                if self.is_picked(f, &key) {
                    self.pick_remove(f, &key);
                } else {
                    self.pick_add(f, &key);
                }
            } else {
                if self.is_picked(f, &key) {
                    return;
                }
                self.picks_clear(f);
                self.pick_add(f, &key);
            }
        } else {
            return;
        }
        self.repick(cx);
    }

    pub(crate) fn apply_range(&mut self, cx: &Cx, range: Option<&UsageRange>) -> bool {
        if !usage_window_set_range(&mut self.window, range) {
            return false;
        }
        set_preference(&self.window);
        // Applying even the same days reads again; custom ranges are never restored from cache.
        self.repick(cx);
        true
    }
}

/// The words a picker shows for an option.
fn option_label(f: FilterId, o: &Json) -> String {
    if f == FilterId::Model {
        return model_label(o);
    }
    let label = o.get("label").str_nonempty();
    if f == FilterId::Activity {
        return activity_label(option_key(o)).to_string();
    }
    let name = label.unwrap_or_else(|| option_key(o));
    if f == FilterId::Project && o.get("gone").bool_is(true) {
        return format!("{name} (removed)");
    }
    name.to_string()
}
