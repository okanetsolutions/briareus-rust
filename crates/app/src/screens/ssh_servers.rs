//! Port of app/screen_ssh_servers.c: the SSH servers page (Ctrl+Shift+H, the sidebar foot's SSH button). It hosts the
//! global, foldered `ProjectSsh` list of every project's servers with their sessions as tabs. Its C companions
//! ssh_servers_list.c and ssh_servers_scope.c only touch `ProjectSsh` state and live in `project::ssh::{list, scope}`.

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::project::ssh::{self, ProjectSsh, project_ssh_scope, servers_ssh_scope_changed};
use crate::store::{self, Request, Slot};
use crate::theme::px;
use briareus_core::api::ApiClient;
use briareus_core::json::Json;
use briareus_core::ssh_servers::{ssh_resource_history, ssh_server_name};
use briareus_core::stats::StatsSeries;
use std::sync::Arc;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub const KIND: ScreenKind = ScreenKind::SshServers;

/// The page's actions, from here up (C `SSH_ACTION`).
pub const SSH_ACTION: i32 = 700;
pub(crate) const TIMER_RESOURCES: usize = 710;

pub fn offered() -> bool {
    ssh::offered() || store::supports("ssh_servers")
}

fn stop_timer(cx: &Cx) {
    if let Some(hwnd) = cx.hwnd() {
        // SAFETY: the timer set on this screen's pane below.
        let _ = unsafe { KillTimer(Some(hwnd), TIMER_RESOURCES) };
    }
}

/// C `SshScreen`.
pub struct SshServersScreen {
    pub ssh: ProjectSsh,
    pub shown: bool,
}

impl Screen for SshServersScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { effective_visibility: true, ..Default::default() }
    }

    fn destroy(&mut self, cx: &Cx) {
        stop_timer(cx);
        self.ssh.destroy(cx);
    }

    fn layout(&mut self, cx: &Cx, doc: &mut Doc) {
        servers_ssh_scope_changed();
        let w = doc.width;
        self.ssh.layout(cx, doc, w);
    }

    fn header(&mut self, cx: &Cx, info: &mut HeaderInfo) {
        info.title = "SSH servers".to_string();
        self.ssh.header(cx, info);
        if self.ssh.loading {
            info.subtitle = "Loading servers\u{2026}".to_string();
        }
    }

    fn action(&mut self, cx: &Cx, action: i32, arg: isize, pt: POINT) {
        self.ssh.action(cx, action, arg, pt);
    }

    fn place(&mut self, cx: &Cx, content: &RECT, scroll_y: i32) {
        let shown = self.shown && ssh::offered();
        self.ssh.place(cx, Some(content), scroll_y, shown);
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        self.shown = shown;
        if shown {
            self.ssh.refresh(cx);
            if store::supports("ssh_servers") && let Some(hwnd) = cx.hwnd() {
                // SAFETY: the pane owns the timer, stopped on hide or destroy.
                unsafe { SetTimer(Some(hwnd), TIMER_RESOURCES, 60_000, None) };
            }
        } else {
            stop_timer(cx);
            self.ssh.place(cx, None, 0, false);
        }
    }

    fn timer(&mut self, cx: &Cx, id: usize) {
        if id == TIMER_RESOURCES && self.shown && store::with_store(|s| s.active) {
            self.ssh.load_resources(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.ssh.refresh(cx);
    }
}

struct ResourceHistory {
    id: f64,
    name: String,
    client: Option<Arc<ApiClient>>,
    scope: String,
    req: Slot,
    lines: Vec<(Option<String>, StatsSeries)>,
    error: Option<String>,
}

impl ResourceHistory {
    fn current(&self) -> bool {
        store::supports("ssh_resources") && self.scope == project_ssh_scope()
            && store::with_store(|s| {
                s.client.as_ref().zip(self.client.as_ref()).is_some_and(|(a, b)| Arc::ptr_eq(a, b))
            })
    }
}

impl Screen for ResourceHistory {
    fn destroy(&mut self, _cx: &Cx) {
        self.req = None;
    }

    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = self.name.clone();
        info.subtitle = "SSH resource history".into();
    }

    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        doc.space(px(12));
        if !self.current() {
            doc.notice(0, w, "SSH resource history is unavailable on this connection.");
        } else if store::is_pending(&self.req) {
            doc.loading(0, w, Some("Loading resource history…"));
        } else if let Some(error) = &self.error {
            doc.notice(0, w, error);
        } else if self.lines.is_empty() {
            doc.notice(0, w, "No resource samples in the last 24 hours.");
        } else {
            doc.section(0, w, "Last 24 hours");
            for (mount, line) in &self.lines {
                if let Some(mount) = mount {
                    doc.section(0, w, mount);
                }
                doc.stats_chart(0, w, line.clone());
            }
        }
    }

    fn visible(&mut self, cx: &Cx, shown: bool) {
        if shown {
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        if !self.current() || store::is_pending(&self.req) {
            return;
        }
        let mut args = Json::object();
        args.set_num("id", self.id);
        self.req = Some(store::call("ssh_resources", args, 0, cx.deliver(|s: &mut Self, cx, req: Request| {
            s.req = None;
            if s.current() {
                let lines = req.result.as_ref().and_then(|j| ssh_resource_history(j, s.id));
                if let Some(lines) = lines.filter(|_| req.ok) {
                    s.lines = lines;
                    s.error = None;
                } else {
                    s.lines.clear();
                    s.error = Some(req.error_or_unexpected());
                }
            }
            cx.relayout();
        })));
        cx.relayout();
    }
}

pub(crate) fn history(row: &Json) -> ScreenRef {
    let id = row.get("id").num().unwrap_or(0.0);
    ScreenRef::new(Some(&format!("ssh-resources:{id:.0}")), ResourceHistory {
        id,
        name: ssh_server_name(row),
        client: store::with_store(|s| s.client.clone()),
        scope: project_ssh_scope(),
        req: None,
        lines: Vec::new(),
        error: None,
    })
}

/// The screen (C `ssh_servers_screen_new`).
pub fn new() -> ScreenRef {
    fn locate(s: &mut dyn Screen) -> Option<&mut ProjectSsh> {
        s.as_any_mut().downcast_mut::<SshServersScreen>().map(|s| &mut s.ssh)
    }
    ScreenRef::new(Some("ssh-servers"), SshServersScreen { ssh: ProjectSsh::new(None, locate, SSH_ACTION), shown: false })
}
