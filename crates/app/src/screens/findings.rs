//! Port of app/screen_findings.c and app/screen_findings_internal.h: the Findings screen, the SSH commands waiting for
//! this device's decision. The review rounds it also queued were retired by the server (core #228); a pull request's
//! stored code reviews are read on its Code reviews tab.

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::ssh_approvals::{self, SSH_APPROVE, SSH_REFRESH, SshApprovals};
use crate::store;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::Findings;

/// C `FindingsScreen`.
pub struct FindingsScreen {
    /// Set right after the screen is wrapped (the view needs its owner); `None` again once destroyed.
    pub ssh: Option<SshApprovals>,
}

/// Why the screen can show nothing for this device, or `None` when SSH approvals are offered.
fn unavailable_reason() -> Option<&'static str> {
    if !store::lists("ssh_requests") {
        return Some("This server does not offer SSH approvals.");
    }
    if !ssh_approvals::offered() {
        return Some("SSH approvals need a Manage token; this device's token cannot list them.");
    }
    None
}

impl Screen for FindingsScreen {
    fn flags(&self) -> ScreenFlags {
        ScreenFlags { detachable: true, ..Default::default() }
    }
    fn destroy(&mut self, _cx: &Cx) {
        self.ssh = None;
    }
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        doc.space(px(14));
        if let Some(ssh) = &mut self.ssh {
            ssh.layout(doc, 0, w);
        }
        if let Some(why) = unavailable_reason() {
            doc.text(0, w, why, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
        }
        doc.space(px(12));
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "\u{2691} Findings".to_string();
        // Blank until a read lands: before it, or after a failed one, the count is not known.
        info.subtitle = match ssh_approvals::counted() {
            None => String::new(),
            Some(0) => "nothing is waiting".to_string(),
            Some(n) => format!("{n} SSH approval{} waiting", if n == 1 { "" } else { "s" }),
        };
    }
    fn action(&mut self, _cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if (SSH_APPROVE..=SSH_REFRESH).contains(&action)
            && let Some(ssh) = &mut self.ssh
        {
            ssh.action(action, arg);
        }
    }
    fn timer(&mut self, _cx: &Cx, id: usize) {
        if let Some(ssh) = &mut self.ssh {
            ssh.timer(id);
        }
    }
    fn visible(&mut self, _cx: &Cx, shown: bool) {
        if let Some(ssh) = &mut self.ssh {
            ssh.visible(shown);
        }
    }
    fn refresh(&mut self, _cx: &Cx) {
        if let Some(ssh) = &mut self.ssh {
            ssh.refresh();
        }
    }
    fn activated(&mut self, _cx: &Cx, active: bool) {
        if active && let Some(ssh) = &mut self.ssh {
            ssh.visible(true);
        }
    }
}

/// The screen (C `findings_screen_new`).
pub fn new() -> ScreenRef {
    let screen = ScreenRef::new(Some("findings"), FindingsScreen { ssh: None });
    let owner = screen.clone();
    screen.with_as(|s: &mut FindingsScreen, _| s.ssh = Some(SshApprovals::new(&owner)));
    screen
}
