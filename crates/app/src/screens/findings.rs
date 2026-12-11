//! Port of app/screen_findings.c and app/screen_findings_internal.h: the Findings screen, the SSH commands waiting for
//! this device's decision and Slack messages pending approval. A pull request's stored reviews live on its Code reviews tab.

use super::{Cx, HeaderInfo, Screen, ScreenFlags, ScreenKind, ScreenRef};
use crate::doc::Doc;
use crate::slack_approvals::{self, SlackApprovals};
use crate::ssh_approvals::{self, SSH_APPROVE, SSH_REFRESH, SshApprovals};
use crate::store;
use crate::theme::{DT_LEFT, DT_WORDBREAK, FontId, px, theme};
use windows::Win32::Foundation::POINT;

pub const KIND: ScreenKind = ScreenKind::Findings;

/// C `FindingsScreen`.
pub struct FindingsScreen {
    /// Set right after the screen is wrapped (the view needs its owner); `None` again once destroyed.
    pub ssh: Option<SshApprovals>,
    pub(crate) slack: SlackApprovals,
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
        self.slack = SlackApprovals::default();
    }
    fn layout(&mut self, _cx: &Cx, doc: &mut Doc) {
        let w = doc.width;
        doc.space(px(14));
        if let Some(ssh) = &mut self.ssh {
            ssh.layout(doc, 0, w);
        }
        if !slack_approvals::offered() && let Some(why) = unavailable_reason() {
            doc.text(0, w, why, FontId::Footnote, theme().muted, DT_LEFT | DT_WORDBREAK);
        }
        self.slack.layout(doc);
        doc.space(px(12));
    }
    fn header(&mut self, _cx: &Cx, info: &mut HeaderInfo) {
        info.title = "\u{2691} Findings".to_string();
        // Blank until a read lands: before it, or after a failed one, the count is not known.
        let ssh = ssh_approvals::counted();
        if slack_approvals::offered() {
            let ssh = if ssh_approvals::offered() { ssh } else { Some(0) };
            info.subtitle = match self.slack.counted().zip(ssh) {
                Some((0, 0)) => "nothing is waiting".to_string(),
                Some((slack, ssh)) => {
                    let n = slack + ssh;
                    format!("{n} approval{} waiting", if n == 1 { "" } else { "s" })
                }
                None => String::new(),
            };
            return;
        }
        info.subtitle = match ssh {
            None => String::new(),
            Some(0) => "nothing is waiting".to_string(),
            Some(n) => format!("{n} SSH approval{} waiting", if n == 1 { "" } else { "s" }),
        };
    }
    fn action(&mut self, cx: &Cx, action: i32, arg: isize, _pt: POINT) {
        if (SSH_APPROVE..=SSH_REFRESH).contains(&action)
            && let Some(ssh) = &mut self.ssh
        {
            ssh.action(action, arg);
        } else if (slack_approvals::APPROVE..=slack_approvals::REFRESH).contains(&action) {
            self.slack.action(cx, action, arg);
        }
    }
    fn timer(&mut self, cx: &Cx, id: usize) {
        if self.ssh.as_mut().is_some_and(|ssh| ssh.timer(id)) {
            self.slack.refresh(cx);
        }
    }
    fn visible(&mut self, cx: &Cx, shown: bool) {
        if let Some(ssh) = &mut self.ssh {
            ssh.visible(shown);
        }
        if shown {
            self.slack.refresh(cx);
        }
    }
    fn refresh(&mut self, cx: &Cx) {
        self.slack.refresh(cx);
        if let Some(ssh) = &mut self.ssh {
            ssh.refresh();
        }
    }
    fn activated(&mut self, cx: &Cx, active: bool) {
        if active {
            self.visible(cx, true);
        }
    }
}

pub fn offered() -> bool {
    ssh_approvals::offered() || slack_approvals::offered()
}

/// The screen (C `findings_screen_new`).
pub fn new() -> ScreenRef {
    let screen = ScreenRef::new(Some("findings"), FindingsScreen { ssh: None, slack: SlackApprovals::default() });
    let owner = screen.clone();
    screen.with_as(|s: &mut FindingsScreen, _| s.ssh = Some(SshApprovals::new(&owner)));
    screen
}
