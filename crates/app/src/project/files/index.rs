//! Port of app/project_files_index.c: the repository's index on this PC, read from and written to the cache off the
//! UI thread, and brought to the tree's commit by walking back through the commits since its own.

use super::internal::*;
use super::offered;
use crate::project::relayout;
use crate::screens::Cx;
use crate::store::{self, Request, request_error_into};
use briareus_core::api::ApiErrorKind;
use briareus_core::json::Json;
use briareus_core::repo::{RepoFile, RepoTree};
use briareus_core::repo_index::{REPO_INDEX_MAX_BYTES, RepoIndex, repo_commit_changes, repo_index_reconcile};
use std::time::Instant;

/// Whether a failed request was an HTTP answer with one of these statuses.
fn http_status_in(req: &Request, statuses: &[i32]) -> bool {
    !req.ok && req.error.as_ref().is_some_and(|e| e.kind == ApiErrorKind::Http && statuses.contains(&e.status))
}

impl ProjectFiles {
    fn index_key(&self) -> String {
        format!("repo-index:{}@{}", self.repo, self.git_ref.as_deref().unwrap_or(""))
    }

    /// The commit the index's files are at, for walking back to: the one it was finished at, else the one a read cut
    /// short was at (the files it lacks are read anyway).
    pub(crate) fn index_base(&self) -> Option<&str> {
        self.index.sha.as_deref().or(self.index.partial.as_deref())
    }

    fn load_done(&mut self, cx: &Cx, seq: u64, found: Option<RepoIndex>) {
        // Let go (another branch, or the tab went) before it was read.
        if self.loading != Some(seq) {
            return;
        }
        self.loading = None;
        self.index = found.unwrap_or_default();
        self.index.git_ref = self.git_ref.clone();
        self.index_read = true;
        self.symbols_stale = false;
        self.find_update();
        self.index_sync(cx);
        relayout(cx);
    }

    /// Reads the index from disk, off the UI thread.
    fn index_load(&mut self, cx: &Cx) {
        self.load_seq += 1;
        let seq = self.load_seq;
        self.loading = Some(seq);
        let key = self.index_key();
        let cache = store::with_store(|s| s.cache.clone());
        let done = self.host.deliver(cx, move |p: &mut ProjectFiles, cx, found: Option<RepoIndex>| p.load_done(cx, seq, found));
        store::async_run_cache(
            move || {
                let cache = cache?;
                let data = cache.bytes(&key)?;
                let mut index = RepoIndex::parse(&data)?;
                index.symbols();
                // An index at the branch's commit is not written again, and pruning goes by the last write.
                cache.touch(&key);
                Some(index)
            },
            done,
        );
    }

    fn index_save(&mut self) {
        // Signed out, or refused (a 401): the cache was just cleared, and the repository's source is not written back.
        if !self.index_read || !self.index_dirty || !store::connected() {
            return;
        }
        // Mid-read, it is saved as partial: the next read takes it up where this one stopped.
        if self.target.is_some() && self.queue.is_some() {
            self.index.sha = None;
            self.index.partial = self.target.clone();
        }
        let key = self.index_key();
        let bytes = self.index.serialize();
        self.index_dirty = false;
        let Some(cache) = store::with_store(|s| s.cache.clone()) else { return };
        // Writing it, off the UI thread too; the bytes are the index as it was when asked.
        store::async_run_cache(move || cache.store_bytes(&bytes, &key), |_| {});
    }

    pub(crate) fn symbols_refresh(&mut self) {
        self.index.symbols();
        self.symbols_stale = false;
        self.symbols_at = Some(Instant::now());
    }

    fn sync_stop(&mut self) {
        self.req_walk = None;
        for slot in &mut self.fetch {
            *slot = None;
        }
        self.queue = None;
        self.queue_next = 0;
        self.fetched = 0;
        self.changed.clear();
        self.target = None;
        self.walk_at = None;
    }

    fn sync_finish(&mut self, cx: &Cx) {
        self.index.sha = self.target.clone();
        self.index.partial = None;
        self.index_dirty = true;
        self.sync_stop();
        self.symbols_refresh();
        self.index_save();
        self.find_update();
        relayout(cx);
    }

    fn sync_fail(&mut self, cx: &Cx, req: &Request) {
        request_error_into(&mut self.index_error, req);
        self.index_save();
        self.sync_stop();
        if self.symbols_stale {
            self.symbols_refresh();
        }
        self.find_update();
        relayout(cx);
    }

    fn fetch_done(&mut self, cx: &Cx, slot: usize, req: Request) {
        self.fetch[slot] = None;
        // A file gone since the tree was read, or refused as a folder, is left out; anything else stops the read.
        let skipped = http_status_in(&req, &[404, 400]);
        if !req.ok && !skipped {
            self.sync_fail(cx, &req);
            return;
        }
        if req.ok
            && let Some(file) = req.result.as_ref().and_then(RepoFile::parse)
            && let Some(content) = &file.content
        {
            // One the tree gave no size for is held to the index's limit here.
            let bytes = self.index.bytes;
            if bytes <= REPO_INDEX_MAX_BYTES && content.len() <= REPO_INDEX_MAX_BYTES - bytes {
                self.index.put(&file.path, file.size, Some(content));
                self.symbols_stale = true;
            }
        }
        self.fetched += 1;
        self.index_dirty = true;
        self.fetch_fill(cx);
        // The progress line, every so often rather than for each file.
        if self.target.is_some() && self.fetched % 25 == 0 {
            relayout(cx);
        }
    }

    fn fetch_fill(&mut self, cx: &Cx) {
        let mut busy = false;
        for i in 0..FETCH_PARALLEL {
            let next = self.queue.as_ref().and_then(|q| q.get(self.queue_next)).cloned();
            if self.fetch[i].is_none()
                && let Some(path) = next
            {
                self.queue_next += 1;
                let mut args = Json::object();
                args.set_str("repo", Some(&self.repo));
                args.set_str("path", Some(&path));
                args.set_str("ref", self.target.as_deref());
                let done = self.host.deliver(cx, move |p: &mut ProjectFiles, cx, req: Request| p.fetch_done(cx, i, req));
                self.fetch[i] = Some(store::call("repo_file", args, 0, done));
            }
            if self.fetch[i].is_some() {
                busy = true;
            }
        }
        if !busy {
            self.sync_finish(cx);
        }
    }

    /// Reads the files the index lacks at the target commit, after dropping the `changed` ones and those the tree has
    /// not.
    fn fetch_start(&mut self, cx: &Cx) {
        let empty = RepoTree::default();
        let tree = self.tree.as_ref().unwrap_or(&empty);
        let fetch = repo_index_reconcile(&mut self.index, tree, &self.changed);
        self.changed.clear();
        // Dropping files renumbers those after them, and the results point at them.
        self.symbols_refresh();
        self.find_update();
        self.index_dirty = true;
        self.queue = Some(fetch);
        self.queue_next = 0;
        self.fetched = 0;
        self.fetch_fill(cx);
        relayout(cx);
    }

    /// Starts the index over: every indexable file is read at the target commit.
    fn index_rebuild(&mut self, cx: &Cx) {
        self.index = RepoIndex::new();
        self.index.git_ref = self.git_ref.clone();
        self.index.partial = self.target.clone();
        self.changed.clear();
        self.fetch_start(cx);
    }

    fn walk_done(&mut self, cx: &Cx, req: Request) {
        self.req_walk = None;
        if !req.ok {
            // A commit GitHub no longer has (a force push) leaves nothing to walk back through.
            if http_status_in(&req, &[404, 422]) {
                self.index_rebuild(cx);
            } else {
                self.sync_fail(cx, &req);
            }
            return;
        }
        let Some(changes) = req.result.as_ref().and_then(repo_commit_changes) else {
            self.index_rebuild(cx);
            return;
        };
        self.changed.extend(changes.paths);
        self.walk_steps += 1;
        // A merge's files are against its first parent, so walking first parents back sees every change on the branch.
        // A truncated commit's list misses files, so even one right after the base needs the whole tree read again.
        match changes.parent {
            None => self.index_rebuild(cx),
            Some(_) if changes.truncated => self.index_rebuild(cx),
            Some(parent) if Some(parent.as_str()) == self.index_base() => self.fetch_start(cx),
            Some(_) if self.walk_steps >= WALK_MAX => self.index_rebuild(cx),
            Some(parent) => {
                self.walk_at = Some(parent);
                self.walk_next(cx);
            }
        }
    }

    fn walk_next(&mut self, cx: &Cx) {
        let mut args = Json::object();
        args.set_str("repo", Some(&self.repo));
        args.set_str("sha", self.walk_at.as_deref());
        let done = self.host.deliver(cx, |p: &mut ProjectFiles, cx, req: Request| p.walk_done(cx, req));
        self.req_walk = Some(store::call("commit", args, 0, done));
    }

    /// Brings the index to the tree's commit, reading it from disk first.
    pub(crate) fn index_sync(&mut self, cx: &Cx) {
        let Some(sha) = self.tree.as_ref().and_then(|t| t.sha.clone()) else { return };
        // While the tree is read, the one shown may be a cached one behind the branch: the answer brings the index on.
        if !offered() || self.req.is_some() {
            return;
        }
        if !self.index_read {
            if self.loading.is_none() {
                self.index_load(cx);
            }
            return;
        }
        if let Some(target) = &self.target {
            if *target == sha {
                return;
            }
            self.index_save();
            self.sync_stop();
        }
        if self.index.sha.as_deref() == Some(sha.as_str()) {
            return;
        }
        self.index_error = None;
        self.target = Some(sha.clone());
        if self.index.sha.is_none() && self.index.partial.as_deref() == Some(sha.as_str()) {
            self.fetch_start(cx);
        } else if self.index_base().is_some() && store::supports("commit") {
            self.walk_steps = 0;
            self.walk_at = Some(sha);
            self.walk_next(cx);
        } else {
            self.index_rebuild(cx);
        }
        relayout(cx);
    }

    /// Lets the index go: another branch has one of its own.
    pub(crate) fn index_drop(&mut self) {
        self.index_save();
        self.sync_stop();
        self.loading = None;
        self.index = RepoIndex::new();
        self.index_read = false;
        self.symbols_stale = false;
        self.index_error = None;
    }
}
