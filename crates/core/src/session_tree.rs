//! Port of core/session_tree.c: an orchestrator's workers drawn under it in a project's conversation list: each
//! conversation's place, how deep it sits and how many workers it holds, and the list with a folded orchestrator's
//! workers left out. No UI here.

use crate::models::Session;

/// A conversation's place in the nested list: its index in the session array it was nested from, how deep it sits (0
/// at the top level, one more than its orchestrator's depth under one), and how many rows sit directly under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionNode {
    pub index: usize,
    pub depth: i32,
    pub workers: usize,
}

/// Where the orchestrator a session names sits on the list; `None` when it is not there, or is the session itself.
fn parent_of(sessions: &[Session], index: usize) -> Option<usize> {
    let parent = sessions[index].raw.get("parentId").str_nonempty()?;
    let i = sessions.iter().position(|s| s.id() == parent)?;
    (i != index).then_some(i)
}

struct Nest<'a> {
    parent: &'a [Option<usize>],
    rows: Vec<SessionNode>,
    drawn: Vec<bool>,
}

impl Nest<'_> {
    fn draw(&mut self, index: usize, depth: i32) {
        if self.drawn[index] {
            return;
        }
        self.drawn[index] = true;
        let at = self.rows.len();
        self.rows.push(SessionNode { index, depth, workers: 0 });
        for i in 0..self.parent.len() {
            if self.drawn[i] || self.parent[i] != Some(index) {
                continue;
            }
            self.rows[at].workers += 1;
            self.draw(i, depth + 1);
        }
    }
}

/// Workers under the orchestrator their `parentId` names, depth first, each keeping the list's order among its
/// siblings. An orchestrator on the list nests its workers whatever its status, a closed one included; only a worker
/// whose orchestrator is missing from the list stays at the top level. In a cycle, the first member in list order is
/// drawn at the top level and the others nest under it. Every session is drawn once.
pub fn sessions_nested(sessions: &[Session]) -> Vec<SessionNode> {
    sessions_nested_with_pins(sessions, &[])
}

/// Pinned sessions are roots ahead of the other roots, including pinned workers.
pub fn sessions_nested_with_pins(sessions: &[Session], pins: &[String]) -> Vec<SessionNode> {
    let parent: Vec<Option<usize>> = (0..sessions.len()).map(|i| {
        if pins.iter().any(|id| id == sessions[i].id()) { None } else { parent_of(sessions, i) }
    }).collect();
    let mut n = Nest { parent: &parent, rows: Vec::with_capacity(sessions.len()), drawn: vec![false; sessions.len()] };
    for id in pins {
        if let Some(i) = sessions.iter().position(|s| s.id() == id) {
            n.draw(i, 0);
        }
    }
    for (i, p) in parent.iter().enumerate() {
        if p.is_none() {
            n.draw(i, 0);
        }
    }
    // What a cycle kept from the top level.
    for i in 0..sessions.len() {
        n.draw(i, 0);
    }
    n.rows
}

/// Orchestrators whose workers are hidden, by conversation id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionFolds {
    pub ids: Vec<String>,
}

impl SessionFolds {
    pub fn contains(&self, id: &str) -> bool {
        self.ids.iter().any(|i| i == id)
    }
    pub fn toggle(&mut self, id: &str) {
        match self.ids.iter().position(|i| i == id) {
            Some(i) => {
                self.ids.remove(i);
            }
            None => self.ids.push(id.to_string()),
        }
    }
    pub fn count(&self) -> usize {
        self.ids.len()
    }
}

/// Marks the row of session `keep` and every row it sits under.
fn mark_kept(rows: &[SessionNode], keep: usize, kept: &mut [bool]) {
    let Some(at) = rows.iter().position(|r| r.index == keep) else { return };
    kept[at] = true;
    let mut depth = rows[at].depth;
    for i in (0..at).rev() {
        if depth <= 0 {
            break;
        }
        if rows[i].depth < depth {
            kept[i] = true;
            depth = rows[i].depth;
        }
    }
}

/// Compacts nested rows in place (truncating `rows`), returning how many stay shown, with worker counts as before
/// folding. Everything under a folded orchestrator is left out, except the conversation at session index `keep` and
/// the orchestrators above it: the open conversation is never hidden, while its sibling workers stay folded away.
pub fn sessions_folded(rows: &mut Vec<SessionNode>, sessions: &[Session], folds: &SessionFolds, keep: Option<usize>) -> usize {
    if folds.ids.is_empty() {
        return rows.len();
    }
    let mut kept = vec![false; rows.len()];
    if let Some(keep) = keep {
        mark_kept(rows, keep, &mut kept);
    }
    let mut out = 0;
    let mut hiding = -1;
    for i in 0..rows.len() {
        let row = rows[i];
        if hiding >= 0 && row.depth > hiding {
            if kept[i] {
                rows[out] = row;
                out += 1;
            }
            continue;
        }
        hiding = if row.workers > 0 && folds.contains(sessions[row.index].id()) { row.depth } else { -1 };
        rows[out] = row;
        out += 1;
    }
    rows.truncate(out);
    out
}
