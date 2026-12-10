//! Shared download action for the repository tree and a pull request's files.

use crate::doc::{ButtonStyle, Doc};
use crate::screens::{Cx, image::save_dialog};
use crate::store::{self, Request, Slot};
use crate::theme::px;

#[derive(Default)]
pub(crate) struct ArchiveDownload {
    pub(crate) request: Slot,
    error: Option<String>,
}

impl ArchiveDownload {
    pub(crate) fn layout(&self, doc: &mut Doc, x: i32, w: i32, action: i32, git_ref: Option<&str>) {
        if git_ref.is_none() || !store::supports("repo_archive") {
            return;
        }
        if let Some(error) = &self.error {
            doc.notice(x, w, error);
            doc.space(px(6));
        }
        let pending = store::is_pending(&self.request);
        let label = if pending { "Downloading archive…" } else { "Download archive" };
        doc.button(x, 0, label, ButtonStyle::Bordered, action, 0, !pending);
        doc.space(px(8));
    }

    pub(crate) fn start(&mut self, repo: &str, git_ref: Option<&str>, done: impl FnOnce(Request) + 'static) {
        if let Some(git_ref) = git_ref
            && store::supports("repo_archive") && !store::is_pending(&self.request)
        {
            self.error = None;
            self.request = Some(store::repo_archive(repo, git_ref, done));
        }
    }

    pub(crate) fn done(&mut self, cx: &Cx, req: Request) {
        self.request = None;
        if let Some(bytes) = req.bytes {
            let repo = req.args.get("repo").str_or("").rsplit('/').next().unwrap_or("");
            let git_ref = req.args.get("ref").str_or("");
            let stem = format!("{repo}-{git_ref}");
            let stem: String = stem.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
            if let Some(path) = save_dialog(&format!("{stem}.tar.gz"), "Save repository archive")
                && std::fs::write(&path, bytes).is_err()
            {
                let _ = std::fs::remove_file(&path);
                self.error = Some("The archive could not be written there.".to_string());
            }
        } else {
            self.error = Some(req.error_text());
        }
        cx.relayout();
    }
}
