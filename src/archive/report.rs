//! The result of a run.

use serde::Serialize;
use url::Url;

use crate::Outcome;

const MAX_WARNINGS: usize = 10;

/// The normal stopping condition of an archive run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stop {
    Limit,
    PageLimit,
    SavedPage,
    Exhausted,
    RepeatedPage,
    /// [`Config::interrupt`](crate::Config::interrupt) was triggered; completed work was kept.
    Interrupted,
}

/// Counts for this invocation. Previous entries are not counted again.
#[derive(Debug, Serialize)]
pub struct Report {
    pub stop: Stop,
    pub pages: usize,
    pub attempted: usize,
    pub saved: usize,
    pub review: usize,
    pub discarded: usize,
    pub duplicates: usize,
    pub unavailable: usize,
    pub evaluation_failures: usize,
    /// A bounded sample; `unavailable` and `evaluation_failures` count all failures.
    pub warnings: Vec<String>,
    /// The browser's next results link, if a complete saved page exposed one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<Url>,
}

impl Report {
    pub(super) fn new() -> Self {
        Self {
            stop: Stop::PageLimit,
            pages: 0,
            attempted: 0,
            saved: 0,
            review: 0,
            discarded: 0,
            duplicates: 0,
            unavailable: 0,
            evaluation_failures: 0,
            warnings: Vec::new(),
            next_page: None,
        }
    }

    pub(super) fn count(&mut self, outcome: Outcome) {
        *match outcome {
            Outcome::Saved => &mut self.saved,
            Outcome::Review => &mut self.review,
            Outcome::Discarded => &mut self.discarded,
            Outcome::Duplicate => &mut self.duplicates,
            Outcome::Unavailable => &mut self.unavailable,
        } += 1;
    }

    /// Add the counts of a follow-up run; its stop reason wins.
    pub(super) fn absorb(&mut self, other: Report) {
        self.stop = other.stop;
        self.pages += other.pages;
        self.attempted += other.attempted;
        self.saved += other.saved;
        self.review += other.review;
        self.discarded += other.discarded;
        self.duplicates += other.duplicates;
        self.unavailable += other.unavailable;
        self.evaluation_failures += other.evaluation_failures;
        for warning in other.warnings {
            self.warn(warning);
        }
        self.next_page = other.next_page;
    }

    pub(super) fn warn(&mut self, text: String) {
        if self.warnings.len() < MAX_WARNINGS {
            self.warnings.push(text);
        }
    }
}
