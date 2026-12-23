//! Port of app/screen_settings_project_review.c: the project form's Code review tab: the PR author, the review rules
//! (the security pass's policy, publishing the review outcome to GitHub, the review benchmark), the errands' and the
//! test steps' runtimes, and QA. The security review is a `Choice` field, the form's only one; a server whose projects
//! lack a key neither shows nor receives it (`row_has`).

use super::FIELDS;
use super::internal::*;
use super::project::FormScreen;
use crate::doc::Doc;
use crate::theme::{px, theme};
use briareus_core::json::Json;

impl FormScreen {
    fn choice_saved(&self, f: usize) -> &str {
        self.row.get(FIELDS[f].key).str().unwrap_or("")
    }

    pub(crate) fn choices_fill(&mut self) {
        for f in 0..F_COUNT {
            if FIELDS[f].kind == FieldKind::Choice {
                self.choices[f] = self.choice_saved(f).to_string();
            }
        }
    }

    pub(crate) fn choice_changed(&self, f: usize) -> bool {
        self.choices[f] != self.choice_saved(f)
    }

    /// Picks choice `index` of `Choice` field `f`; false when it names none or the field is not offered.
    pub(crate) fn choose(&mut self, f: usize, index: usize) -> bool {
        if f >= F_COUNT || FIELDS[f].kind != FieldKind::Choice || !self.field_offered(f) {
            return false;
        }
        let Some(choice) = FIELDS[f].choices.get(index) else { return false };
        self.choices[f] = choice.value.to_string();
        true
    }

    fn choice_index(&self, f: usize) -> Option<usize> {
        FIELDS[f].choices.iter().position(|c| c.value == self.choices[f])
    }

    /// Puts choice field `f` into `body`; `None` when it did, else why it cannot be sent. Left empty (a row from before
    /// the setting), the server keeps what it has; a value the field does not list is refused.
    pub(crate) fn choice_value(&self, f: usize, body: &mut Json) -> Option<String> {
        let d = &FIELDS[f];
        let v = self.choices[f].as_str();
        if v.is_empty() {
            body.remove(d.key);
            return None;
        }
        if self.choice_index(f).is_some() {
            body.set(d.key, v);
            return None;
        }
        let titles = d.choices.iter().map(|c| c.title).collect::<Vec<_>>().join(", ");
        Some(format!("Pick one of {titles} for {}.", d.label))
    }

    // MARK: Layout

    fn rule(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        if !self.field_offered(f) {
            return;
        }
        self.check(doc, x, w, f);
        if let Some(n) = rule_note(f, self.bools[f]) {
            note(doc, x, w, n);
        }
    }

    fn choice(&mut self, doc: &mut Doc, x: i32, w: i32, f: usize) {
        if !self.field_offered(f) {
            return;
        }
        let d = &FIELDS[f];
        doc.field_label(x, w, d.label, theme().ink, d.hint);
        doc.space(px(6));
        let titles: Vec<&str> = d.choices.iter().take(CHOICE_STRIDE as usize).map(|c| c.title).collect();
        doc.segments(x, w, &titles, self.choice_index(f), ACT_CHOOSE, f as isize * CHOICE_STRIDE, true);
        doc.space(px(14));
    }

    pub(crate) fn review_layout(&mut self, doc: &mut Doc, x: i32, col: i32) {
        self.field(doc, x, (col - 2 * px(14)) / 3, F_REVIEW_AUTHOR);
        self.choice(doc, x, col, F_SECURITY_REVIEW);
        self.rule(doc, x, col, F_ENFORCE_OUTCOME);
        self.rule(doc, x, col, F_BENCHMARK);
        self.runtime_row(doc, x, col, R_REVIEW);
        // Each step runs on the code review's runtime unless it names one, whether an errand starts it or a QA run does.
        self.runtime_row(doc, x, col, R_TEST_SHEET);
        self.runtime_row(doc, x, col, R_TEST_RUN);
        self.check(doc, x, col, F_TEST_RUN);
        doc.space(px(4));
        self.field(doc, x, col, F_QA_NOTES);
        self.field(doc, x, col, F_SHEET_STEPS);
    }
}

fn rule_note(f: usize, on: bool) -> Option<&'static str> {
    if f == F_ENFORCE_OUTCOME {
        return Some(if on {
            "Each pull request's review outcome is written to its head as briareus/code-review, and its approvals as briareus/approvals, which branch protection can require. The project's GitHub account (or GITHUB_TOKEN fallback) must be allowed to write commit statuses."
        } else {
            "The outcome is still computed and shown here; nothing is written to GitHub."
        });
    }
    if f == F_BENCHMARK && on {
        return Some("A benchmark run opens pull requests and branches in this repository and closes them again: keep it for a repository nobody works in.");
    }
    None
}
