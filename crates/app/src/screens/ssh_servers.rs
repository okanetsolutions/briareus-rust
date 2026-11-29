//! Port of app/screen_ssh_servers.c: the SSH servers page (Ctrl+Shift+H, the sidebar foot's SSH button). It hosts the
//! global, foldered `ProjectSsh` list of every project's servers with their sessions as tabs. Its C companions
//! ssh_servers_list.c and ssh_servers_scope.c only touch `ProjectSsh` state and live in `project::ssh::{list, scope}`.

use super::{Cx, HeaderInfo, Screen, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::project::ssh::{self, ProjectSsh, servers_ssh_scope_changed};
use windows::Win32::Foundation::{POINT, RECT};

pub const KIND: ScreenKind = ScreenKind::SshServers;

/// The page's actions, from here up (C `SSH_ACTION`).
pub const SSH_ACTION: i32 = 700;

/// C `SshScreen`.
pub struct SshServersScreen {
    pub ssh: ProjectSsh,
    pub shown: bool,
}

impl Screen for SshServersScreen {
    fn destroy(&mut self, cx: &Cx) {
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
        } else {
            self.ssh.place(cx, None, 0, false);
        }
    }

    fn refresh(&mut self, cx: &Cx) {
        self.ssh.refresh(cx);
    }
}

/// The screen (C `ssh_servers_screen_new`).
pub fn new() -> ScreenRef {
    fn locate(s: &mut dyn Screen) -> Option<&mut ProjectSsh> {
        s.as_any_mut().downcast_mut::<SshServersScreen>().map(|s| &mut s.ssh)
    }
    ScreenRef::new(Some("ssh-servers"), SshServersScreen { ssh: ProjectSsh::new(None, locate, SSH_ACTION), shown: false })
}
