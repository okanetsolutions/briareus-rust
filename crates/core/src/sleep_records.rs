//! Port of core/sleep_records.c: the sleep wall's connection-scoped session metadata and sequence watermarks, and the
//! pacing of its /sessions refreshes. Displayed sessions are never eviction candidates.

use crate::models::Session;
use crate::sleep::{SLEEP_PANES, SLEEP_RECORDS, SleepWall, sleep_session_priority};
use std::cmp::Ordering;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SleepRecord {
    pub session: Session,
    pub cursor: i32,
    pub used: u64,
    pub live: bool,
}

/// The sequence an evicted session had reached, so it resumes there when it comes back.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SleepWatermark {
    pub id: String,
    pub cursor: i32,
    pub used: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SleepRecords {
    /// At most SLEEP_RECORDS.
    pub items: Vec<SleepRecord>,
    /// At most SLEEP_RECORDS.
    pub marks: Vec<SleepWatermark>,
    pub serial: u64,
}

fn nonempty(z: Option<&str>) -> bool {
    z.is_some_and(|z| !z.is_empty())
}

fn displayed(wall: &SleepWall, id: &str) -> bool {
    wall.panes[..SLEEP_PANES].iter().any(|p| p.session.as_ref().is_some_and(|s| s.raw.get("id").str() == Some(id)))
}

fn priority(a: &SleepRecord, b: &SleepRecord) -> Ordering {
    let (aa, ba) = (a.session.is_active(), b.session.is_active());
    if aa != ba {
        return aa.cmp(&ba);
    }
    if aa && a.live != b.live {
        return a.live.cmp(&b.live);
    }
    if aa && a.live && a.used != b.used {
        return a.used.cmp(&b.used);
    }
    sleep_session_priority(&a.session, &b.session).then(a.used.cmp(&b.used))
}

impl SleepRecords {
    pub fn new() -> SleepRecords {
        SleepRecords::default()
    }

    /// The record of this session (`sleep_records_find`).
    pub fn find(&self, id: &str) -> Option<usize> {
        if id.is_empty() {
            return None;
        }
        self.items.iter().position(|r| r.session.raw.get("id").str() == Some(id))
    }

    fn mark_find(&self, id: &str) -> Option<usize> {
        self.marks.iter().position(|m| m.id == id)
    }

    fn remember(&mut self, id: &str, cursor: i32) {
        if cursor <= 0 {
            return;
        }
        let at = match self.mark_find(id) {
            Some(at) => at,
            None => {
                let mark = SleepWatermark { id: id.to_string(), cursor: 0, used: 0 };
                if self.marks.len() == SLEEP_RECORDS {
                    let mut slot = 0;
                    for i in 1..self.marks.len() {
                        if self.marks[i].used < self.marks[slot].used {
                            slot = i;
                        }
                    }
                    self.marks[slot] = mark;
                    slot
                } else {
                    self.marks.push(mark);
                    self.marks.len() - 1
                }
            }
        };
        if cursor > self.marks[at].cursor {
            self.marks[at].cursor = cursor;
        }
        self.serial += 1;
        self.marks[at].used = self.serial;
    }

    /// Copies `s` in. `None` rejects older metadata or a lower-priority admission; `force` admits requested and
    /// displayed sessions (`sleep_records_put`).
    pub fn put(&mut self, s: &Session, wall: &SleepWall, force: bool) -> Option<usize> {
        let id = s.raw.get("id").str();
        if !nonempty(id) || !nonempty(s.repo()) {
            return None;
        }
        let id = id.unwrap_or_default();
        if let Some(at) = self.find(id) {
            let record = &mut self.items[at];
            let old = record.session.raw.get("updatedAt").str();
            let next = s.raw.get("updatedAt").str();
            if let (Some(old), Some(next)) = (old, next)
                && old > next
            {
                return None;
            }
            if !record.session.raw.equal(&s.raw) {
                record.session = s.clone();
                if !s.is_active() {
                    record.live = false;
                }
            }
            return Some(at);
        }
        // Capture an evicted identity's cursor before remembering the next victim can replace its cache entry.
        let mark = self.mark_find(id);
        let cursor = mark.map_or(0, |m| self.marks[m].cursor);
        if let Some(m) = mark {
            self.serial += 1;
            self.marks[m].used = self.serial;
        }
        let at = if self.items.len() < SLEEP_RECORDS {
            self.items.push(SleepRecord::default());
            self.items.len() - 1
        } else {
            let incoming = SleepRecord { session: s.clone(), cursor: 0, used: self.serial + 1, live: false };
            let mut at: Option<usize> = None;
            for (i, r) in self.items.iter().enumerate() {
                if displayed(wall, r.session.raw.get("id").str_or("")) {
                    continue;
                }
                if at.is_none_or(|a| priority(r, &self.items[a]) == Ordering::Less) {
                    at = Some(i);
                }
            }
            let at = at?;
            if !force && priority(&incoming, &self.items[at]) == Ordering::Less {
                return None;
            }
            let (victim, victim_cursor) = (self.items[at].session.raw.get("id").str_or("").to_string(), self.items[at].cursor);
            self.remember(&victim, victim_cursor);
            at
        };
        self.serial += 1;
        self.items[at] = SleepRecord { session: s.clone(), cursor, used: self.serial, live: false };
        Some(at)
    }

    /// Marks a record used now (`sleep_records_touch`).
    pub fn touch(&mut self, slot: usize) {
        if slot >= self.items.len() {
            return;
        }
        self.serial += 1;
        let r = &mut self.items[slot];
        r.used = self.serial;
        r.live = r.session.is_active();
    }

    /// Forgets a session and its watermark (`sleep_records_delete`).
    pub fn delete(&mut self, id: &str) {
        if let Some(at) = self.find(id) {
            self.items.swap_remove(at);
        }
        if let Some(at) = self.mark_find(id) {
            self.marks.swap_remove(at);
        }
    }

    /// Forgets everything (`sleep_records_free`).
    pub fn clear(&mut self) {
        *self = SleepRecords::default();
    }
}

/// All refresh triggers share a 30-second read-start floor; repeated rejected or failed snapshots back off to 60s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SleepRefresh {
    pub due: u64,
    pub not_before: u64,
    pub failures: u32,
}

pub fn sleep_refresh_hint(r: &mut SleepRefresh, now: u64) {
    if r.due > now {
        r.due = now;
    }
}

pub fn sleep_refresh_due(r: &SleepRefresh, now: u64) -> bool {
    now >= r.due && now >= r.not_before
}

pub fn sleep_refresh_started(r: &mut SleepRefresh, now: u64) {
    r.due = now + 30000;
    r.not_before = r.due;
}

pub fn sleep_refresh_finished(r: &mut SleepRefresh, now: u64, accepted: bool) {
    if accepted {
        r.failures = 0;
        return;
    }
    if r.failures < 2 {
        r.failures += 1;
    }
    let due = now + if r.failures == 1 { 30000 } else { 60000 };
    if due > r.not_before {
        r.not_before = due;
    }
    r.due = r.not_before;
}
