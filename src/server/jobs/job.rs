//! One search as the pages see it.

use anyhow::Result;
use serde::Serialize;

use crate::{Challenge, Outcome, Progress, Report, Stop};

/// What kind of search a job runs, as the pages see it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobKind {
    #[default]
    Similar,
    Search,
}

/// Where a job is in its life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum JobState {
    /// Waiting for the searches ahead of it.
    #[default]
    Queued,
    Running,
    /// Paused at a Yandex CAPTCHA until Continue or Stop.
    Verifying,
    Done,
    /// Stopped while running, or cancelled while queued.
    Stopped,
    Failed,
}

impl JobState {
    pub(super) fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Verifying)
    }

    /// Holds the worker: running, or paused at a CAPTCHA.
    pub(super) fn started(self) -> bool {
        matches!(self, Self::Running | Self::Verifying)
    }
}

/// The state of one search, as the pages poll it.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Job {
    pub(crate) id: u64,
    pub(crate) kind: JobKind,
    /// The gallery (folder name) the job writes to.
    pub(crate) gallery: String,
    /// The seed image of a similar search; empty for a new gallery.
    pub(crate) seed: String,
    /// The query of a new gallery.
    pub(crate) query: Option<String>,
    pub(crate) state: JobState,
    /// For a queued job, its place in line: 1 starts next.
    pub(crate) position: usize,
    /// A stop was requested; the job ends after the current download.
    pub(crate) stopping: bool,
    pub(crate) page: usize,
    pub(crate) max_pages: usize,
    pub(crate) attempt: usize,
    pub(crate) limit: usize,
    pub(crate) saved: usize,
    pub(crate) review: usize,
    pub(crate) duplicates: usize,
    pub(crate) unavailable: usize,
    /// Results that were already archived and are now linked to the seed.
    pub(crate) linked: usize,
    pub(crate) error: Option<String>,
    /// A Yandex verification page to open in the browser.
    pub(crate) challenge: Option<String>,
    /// How many times this search met a CAPTCHA.
    pub(crate) verifications: usize,
    /// A failed search can be queued again with the same settings.
    pub(crate) can_retry: bool,
}

impl Job {
    /// Settle the job with the result of its run.
    pub(super) fn finish(&mut self, result: Result<Report>) {
        match result {
            Ok(report) => {
                self.state = if report.stop == Stop::Interrupted {
                    JobState::Stopped
                } else {
                    JobState::Done
                };
                self.page = self.page.max(report.pages);
            }
            Err(error) => {
                let challenge = error
                    .downcast_ref::<Challenge>()
                    .map(|challenge| challenge.url.to_string());
                // Stopped while paused at a CAPTCHA: a stop, not a failure.
                if self.stopping && challenge.is_some() {
                    self.state = JobState::Stopped;
                    self.challenge = None;
                    return;
                }
                self.state = JobState::Failed;
                self.can_retry = true;
                self.error = Some(if challenge.is_some() {
                    "Yandex asked for a CAPTCHA. Solve it in your browser, then try again.".into()
                } else {
                    format!("{error:#}")
                });
                self.challenge = challenge;
            }
        }
    }

    /// Update the counts from a progress event.
    pub(super) fn record(&mut self, event: Progress) {
        match event {
            Progress::FetchingPage { page, max_pages } => {
                self.page = page;
                self.max_pages = max_pages;
            }
            Progress::FetchingOriginal { attempt, .. } => self.attempt = attempt,
            Progress::OriginalDone { outcome, .. } => match outcome {
                Outcome::Saved => self.saved += 1,
                Outcome::Review => self.review += 1,
                Outcome::Duplicate => self.duplicates += 1,
                Outcome::Unavailable => self.unavailable += 1,
                _ => {}
            },
            Progress::PageProcessed {
                already_archived, ..
            } => self.linked += already_archived,
            _ => {}
        }
    }
}
