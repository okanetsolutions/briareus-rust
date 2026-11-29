//! Port of core/mail_group.c: account-scoped conversations over a newest-first mail snapshot.

use crate::mail::MailMessage;
use crate::strutil;

/// One conversation: indices into the snapshot it was built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MailGroup {
    /// The newest message.
    pub primary: usize,
    /// Oldest first.
    pub members: Vec<usize>,
    pub unread: bool,
    pub starred: bool,
    /// Classified by the primary message alone.
    pub notification: bool,
}

/// Provider category labels or an automated sender.
pub fn mail_message_is_notification(m: &MailMessage) -> bool {
    const LABELS: [&str; 4] = ["CATEGORY_PROMOTIONS", "CATEGORY_UPDATES", "CATEGORY_SOCIAL", "CATEGORY_FORUMS"];
    if m.labels.iter().any(|l| LABELS.contains(&l.as_str())) {
        return true;
    }
    const SENDERS: [&str; 6] = ["noreply", "no-reply", "donotreply", "notifications@", "notify@", "mailer-daemon"];
    SENDERS.iter().any(|s| strutil::icontains(&m.sender, s))
}

fn same_thread(a: &MailMessage, b: &MailMessage) -> bool {
    a.account_id == b.account_id && a.thread_id.as_deref().is_some_and(|t| !t.is_empty()) && a.thread_id == b.thread_id
}

/// Groups `messages`, newest first as `MailMessages::append` leaves them, without changing them. With `threads`
/// false every message is separate; empty thread ids never join other messages.
pub fn mail_groups_build(messages: &[MailMessage], threads: bool) -> Vec<MailGroup> {
    let mut used = vec![false; messages.len()];
    let mut groups = Vec::new();
    for i in 0..messages.len() {
        if used[i] {
            continue;
        }
        let mut c = MailGroup { primary: i, ..Default::default() };
        for k in i..messages.len() {
            if k != i && (!threads || !same_thread(&messages[i], &messages[k])) {
                continue;
            }
            used[k] = true;
            c.members.push(k);
            c.unread |= !messages[k].is_read;
            c.starred |= messages[k].is_starred;
        }
        c.members.reverse();
        c.notification = mail_message_is_notification(&messages[i]);
        groups.push(c);
    }
    groups
}
