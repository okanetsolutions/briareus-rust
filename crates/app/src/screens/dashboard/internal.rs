//! Port of app/screen_dashboard_internal.h: the 📊 Dashboard's state and the parts its files share.
//!
//! The 📊 Dashboard: what every project spent over a window, as the web dashboard's home pane draws it from the usage
//! ledger (`GET /usage/all`). The totals as tiles, tokens and cost per day or month as bars, the most expensive
//! sessions, and the spend by project, activity, provider and model, each with a ring of its share of the tokens. The
//! window and six filters narrow the ledger; current account quotas are independent. Reading it needs an Admin token.

use crate::common::Poller;
use crate::store::{Slot, with_store};
use crate::theme::Color;
use briareus_core::json::Json;
use briareus_core::usage::{UsageRange, UsageWindow};
use std::cell::RefCell;
use std::time::Instant;

pub(crate) const ACT_PERIOD: i32 = 1000;
pub(crate) const ACT_REFRESH: i32 = 1001;
pub(crate) const ACT_FILTER: i32 = 1002;
pub(crate) const ACT_CLEAR: i32 = 1003;
pub(crate) const ACT_ROW: i32 = 1004;
pub(crate) const ACT_OPEN_SESSION: i32 = 1005;
pub(crate) const ACT_BAR: i32 = 1006;

pub(crate) const TIMER_POLL: usize = 1;

/// A breakdown row's argument is its filter times the stride plus its index.
pub(crate) const ROW_STRIDE: isize = 100000;

/// The most options a picker lists; the window's sessions can run to thousands.
pub(crate) const MENU_CAP: usize = 60;

/// The ledger's filters, in the order of their pickers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterId {
    Project,
    Model,
    Activity,
    Provider,
    Account,
    Session,
}

pub(crate) const F_COUNT: usize = 6;

impl FilterId {
    pub(crate) const ALL: [FilterId; F_COUNT] =
        [FilterId::Project, FilterId::Model, FilterId::Activity, FilterId::Provider, FilterId::Account, FilterId::Session];
    pub(crate) fn index(self) -> usize {
        self as usize
    }
    pub(crate) fn from_index(i: isize) -> Option<FilterId> {
        usize::try_from(i).ok().and_then(|i| FilterId::ALL.get(i).copied())
    }
}

thread_local! {
    /// The window is remembered while the app runs; each screen owns its active query (C `screen_dashboard_preference`).
    static PREFERENCE: RefCell<UsageWindow> = RefCell::new(UsageWindow::default());
}

pub(crate) fn preference() -> UsageWindow {
    PREFERENCE.with(|p| p.borrow().clone())
}

pub(crate) fn set_preference(window: &UsageWindow) {
    PREFERENCE.with(|p| *p.borrow_mut() = window.clone());
}

/// C `DashboardScreen`.
#[derive(Default)]
pub struct DashboardScreen {
    pub(crate) window: UsageWindow,
    /// The payload on screen.
    pub(crate) data: Option<Json>,
    /// The query it answered: a pick shows the loader until its own answer lands.
    pub(crate) data_key: Option<String>,
    /// What the pickers offer, from the last payload: the whole window's, never the pick's.
    pub(crate) options: Option<Json>,
    pub(crate) picks: [Vec<String>; F_COUNT],
    pub(crate) error: Option<String>,
    pub(crate) req: Slot,
    pub(crate) accounts: Option<Json>,
    pub(crate) accounts_error: Option<String>,
    pub(crate) accounts_req: Slot,
    pub(crate) status_reqs: Vec<Slot>,
    pub(crate) quota_fresh: bool,
    /// The quota reads' Retry-After deadline (C `quota_retry_until`, in GetTickCount64 ms).
    pub(crate) quota_retry_until: Option<Instant>,
    pub(crate) poller: Poller,
}

// MARK: - Rings

/// The categorical series colours (tokens.rs), the only place a hue means which one: four slots and the tail's grey.
pub(crate) const SERIES_SLOTS: usize = crate::tokens::CHART_SLOTS as usize;

/// shareSeries: the first four rows that spent get a colour each, every other row that spent is summed into Other, and
/// under three slices there is no ring at all (one is a circle, two a ratio the rows already say).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Ring {
    pub(crate) share: [f64; SERIES_SLOTS + 1],
    pub(crate) color: [Color; SERIES_SLOTS + 1],
    pub(crate) count: usize,
}

// MARK: - Store shims

// TODO(wire): core::cache. `Store::cache` is the wire shim's `DiskCache` (key first); core's takes the value first.
pub(crate) fn cache_store(value: &Json, key: &str) {
    if let Some(cache) = with_store(|s| s.cache.clone()) {
        cache.store(key, value);
    }
}

pub(crate) fn cache_value(key: &str) -> Option<Json> {
    with_store(|s| s.cache.clone()).and_then(|c| c.value(key))
}

/// The usage range dialog (C `dialog_usage_range`): the new range on Apply.
// TODO(wire): core::usage. `dialogs::dialog_usage_range` still takes the wire shim's `UsageRange`.
pub(crate) fn range_dialog(owner: windows::Win32::Foundation::HWND, range: &UsageRange) -> Option<UsageRange> {
    let shim = crate::wire::usage::UsageRange { from: range.from.clone(), to: range.to.clone() };
    crate::dialogs::dialog_usage_range(owner, &shim).map(|r| UsageRange { from: r.from, to: r.to })
}

/// A test store's response cache in `directory`.
// TODO(wire): core::cache, as above.
#[cfg(test)]
pub(crate) fn test_cache(directory: &std::path::Path) {
    let cache = crate::wire::cache::DiskCache::new(directory);
    with_store(|s| s.cache = Some(cache));
}
