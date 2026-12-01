//! Background searches started from the served pages: similar images for an
//! archived image, or a new gallery from a search query. One runs at a time,
//! which also keeps the request rate to Yandex modest.

use std::{
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Challenge, Config, Interrupt, Outcome, Progress, Stop, archive_similar,
    archive_with_challenge_retry,
};

/// What the gallery asks for when it searches for similar images.
#[derive(Debug, Deserialize)]
pub(super) struct SimilarRequest {
    pub(super) id: String,
    pub(super) max_pages: usize,
    pub(super) limit: usize,
}

/// What a background job does.
#[derive(Debug, Clone)]
pub(super) enum Task {
    /// Archive images similar to an archived image into its gallery.
    Similar { seed: String },
    /// Archive a text query or Yandex Images URL into a new gallery.
    Search { query: String },
}

/// Where a job writes and how much it may fetch.
pub(super) struct Target {
    pub(super) dir: PathBuf,
    pub(super) gallery: String,
    pub(super) max_pages: usize,
    pub(super) limit: usize,
}

/// What kind of search a job runs, as the pages see it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobKind {
    #[default]
    Similar,
    Search,
}

/// Where a job is in its life.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JobState {
    #[default]
    Running,
    Done,
    Stopped,
    Failed,
}

/// The state of the current or most recent search, as the gallery polls it.
#[derive(Debug, Clone, Default, Serialize)]
pub(super) struct Job {
    pub(super) id: u64,
    pub(super) kind: JobKind,
    /// The gallery (folder name) the job writes to.
    pub(super) gallery: String,
    /// The seed image of a similar search; empty for a new gallery.
    pub(super) seed: String,
    /// The query of a new gallery.
    pub(super) query: Option<String>,
    pub(super) state: JobState,
    /// A stop was requested; the job ends after the current download.
    pub(super) stopping: bool,
    pub(super) page: usize,
    pub(super) max_pages: usize,
    pub(super) attempt: usize,
    pub(super) limit: usize,
    pub(super) saved: usize,
    pub(super) review: usize,
    pub(super) duplicates: usize,
    pub(super) unavailable: usize,
    /// Results that were already archived and are now linked to the seed.
    pub(super) linked: usize,
    pub(super) error: Option<String>,
    /// A Yandex verification page to open in the browser.
    pub(super) challenge: Option<String>,
}

/// Runs at most one search at a time on a worker thread.
#[derive(Clone, Default)]
pub(super) struct Jobs {
    current: Arc<Mutex<Option<Job>>>,
    interrupt: Arc<Mutex<Option<Interrupt>>>,
    launch: Arc<Mutex<()>>,
}

impl Jobs {
    /// Hold this from choosing a gallery and writing its first files until
    /// the job starts, so two requests cannot both pass [`Jobs::prepare`] and
    /// write into the library before one of them is refused.
    pub(super) fn launching(&self) -> MutexGuard<'_, ()> {
        lock(&self.launch)
    }

    fn running(&self) -> bool {
        lock(&self.current)
            .as_ref()
            .is_some_and(|job| job.state == JobState::Running)
    }

    pub(super) fn latest(&self) -> Option<Job> {
        lock(&self.current).clone()
    }

    pub(super) fn stop(&self) -> bool {
        let requested = lock(&self.interrupt)
            .as_ref()
            .map(Interrupt::trigger)
            .is_some();
        if requested {
            self.update(|job| job.stopping = true);
        }
        requested
    }

    /// Check the limits and that no other job runs, before any files are created.
    pub(super) fn prepare(&self, base: &Config, target: &Target) -> Result<Config> {
        let mut config = base.clone();
        config.output.clone_from(&target.dir);
        config.max_pages = target.max_pages;
        config.limit = target.limit;
        config.offline = true;
        config.interrupt = Interrupt::new();
        config.validate()?;
        ensure!(!self.running(), BUSY);
        Ok(config)
    }

    pub(super) fn start(&self, config: Config, target: Target, task: Task) -> Result<Job> {
        let job = {
            let mut current = lock(&self.current);
            ensure!(
                current
                    .as_ref()
                    .is_none_or(|job| job.state != JobState::Running),
                BUSY
            );
            let (kind, seed, query) = match &task {
                Task::Similar { seed } => (JobKind::Similar, seed.to_ascii_lowercase(), None),
                Task::Search { query } => (JobKind::Search, String::new(), Some(query.clone())),
            };
            let job = Job {
                id: current.as_ref().map_or(1, |job| job.id + 1),
                kind,
                gallery: target.gallery,
                seed,
                query,
                state: JobState::Running,
                max_pages: config.max_pages,
                limit: config.limit,
                ..Job::default()
            };
            *current = Some(job.clone());
            // Publish the stop handle with the job, so a stop request that
            // sees the running job can always reach it.
            *lock(&self.interrupt) = Some(config.interrupt.clone());
            job
        };
        let jobs = self.clone();
        thread::spawn(move || {
            let progress = |event| jobs.update(|job| record(job, event));
            // A panic must not leave the job "running" and block every later search.
            let result = panic::catch_unwind(AssertUnwindSafe(|| match task {
                Task::Similar { seed } => {
                    archive_similar(&seed, None, &config, progress, |_| false)
                }
                Task::Search { query } => {
                    archive_with_challenge_retry(&query, &config, progress, |_| false)
                }
            }))
            .unwrap_or_else(|_| Err(anyhow!("the search stopped unexpectedly")));
            *lock(&jobs.interrupt) = None;
            jobs.update(|job| match result {
                Ok(report) => {
                    job.state = if report.stop == Stop::Interrupted {
                        JobState::Stopped
                    } else {
                        JobState::Done
                    };
                    job.pages_from(report.pages);
                }
                Err(error) => {
                    job.state = JobState::Failed;
                    job.challenge = error
                        .downcast_ref::<Challenge>()
                        .map(|challenge| challenge.url.to_string());
                    job.error = Some(if job.challenge.is_some() {
                        "Yandex asked for verification. Open the verification page, \
                         complete it, and try again."
                            .into()
                    } else {
                        format!("{error:#}")
                    });
                }
            });
        });
        Ok(job)
    }

    fn update(&self, change: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.current).as_mut() {
            change(job);
        }
    }
}

impl Job {
    fn pages_from(&mut self, pages: usize) {
        self.page = self.page.max(pages);
    }
}

fn record(job: &mut Job, event: Progress) {
    match event {
        Progress::FetchingPage { page, max_pages } => {
            job.page = page;
            job.max_pages = max_pages;
        }
        Progress::FetchingOriginal { attempt, .. } => job.attempt = attempt,
        Progress::OriginalDone { outcome, .. } => match outcome {
            Outcome::Saved => job.saved += 1,
            Outcome::Review => job.review += 1,
            Outcome::Duplicate => job.duplicates += 1,
            Outcome::Unavailable => job.unavailable += 1,
            _ => {}
        },
        Progress::PageProcessed {
            already_archived, ..
        } => job.linked += already_archived,
        _ => {}
    }
}

const BUSY: &str = "another search is already running; wait for it or stop it";

// A panic on another thread must not make every later request fail.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_out_of_range_settings_before_starting() {
        let jobs = Jobs::default();
        let target = |max_pages, limit| Target {
            dir: PathBuf::from("unused"),
            gallery: "g".into(),
            max_pages,
            limit,
        };
        assert!(jobs.prepare(&Config::default(), &target(0, 10)).is_err());
        assert!(jobs.prepare(&Config::default(), &target(2, 0)).is_err());
        let config = jobs.prepare(&Config::default(), &target(2, 5)).unwrap();
        assert_eq!((config.max_pages, config.limit), (2, 5));
        assert!(config.offline);
        assert!(jobs.latest().is_none());
        assert!(!jobs.stop());
    }

    #[test]
    fn progress_events_update_the_counts() {
        let mut job = Job::default();
        record(
            &mut job,
            Progress::FetchingPage {
                page: 2,
                max_pages: 3,
            },
        );
        record(
            &mut job,
            Progress::OriginalDone {
                attempt: 1,
                limit: 5,
                outcome: Outcome::Saved,
            },
        );
        record(
            &mut job,
            Progress::PageProcessed {
                page: 2,
                originals: 4,
                already_archived: 2,
                attempted: 1,
            },
        );
        assert_eq!((job.page, job.saved, job.linked), (2, 1, 2));
    }
}
