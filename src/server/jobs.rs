//! Background similar-image searches started from the served gallery.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{Challenge, Config, Interrupt, Outcome, Progress, Stop, archive_similar};

/// What the gallery asks for when it starts a search.
#[derive(Debug, Deserialize)]
pub(super) struct SimilarRequest {
    pub(super) id: String,
    pub(super) max_pages: usize,
    pub(super) limit: usize,
}

/// The state of the current or most recent search, as the gallery polls it.
#[derive(Debug, Clone, Default, Serialize)]
pub(super) struct Job {
    pub(super) id: u64,
    pub(super) seed: String,
    /// `running`, `done`, `stopped`, or `failed`.
    pub(super) state: &'static str,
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
}

impl Jobs {
    pub(super) fn latest(&self) -> Option<Job> {
        lock(&self.current).clone()
    }

    pub(super) fn stop(&self) -> bool {
        lock(&self.interrupt)
            .as_ref()
            .map(Interrupt::trigger)
            .is_some()
    }

    pub(super) fn start(&self, base: &Config, request: SimilarRequest) -> Result<Job> {
        let mut config = base.clone();
        config.max_pages = request.max_pages;
        config.limit = request.limit;
        config.offline = true;
        config.interrupt = Interrupt::new();
        config.validate()?;
        let job = {
            let mut current = lock(&self.current);
            ensure!(
                current.as_ref().is_none_or(|job| job.state != "running"),
                "a similar-image search is already running"
            );
            let job = Job {
                id: current.as_ref().map_or(1, |job| job.id + 1),
                seed: request.id.to_ascii_lowercase(),
                state: "running",
                max_pages: config.max_pages,
                limit: config.limit,
                ..Job::default()
            };
            *current = Some(job.clone());
            job
        };
        *lock(&self.interrupt) = Some(config.interrupt.clone());
        let jobs = self.clone();
        let seed = job.seed.clone();
        thread::spawn(move || {
            let result = archive_similar(
                &seed,
                None,
                &config,
                |event| jobs.update(|job| record(job, event)),
                |_| false,
            );
            *lock(&jobs.interrupt) = None;
            jobs.update(|job| match result {
                Ok(report) => {
                    job.state = if report.stop == Stop::Interrupted {
                        "stopped"
                    } else {
                        "done"
                    };
                    job.pages_from(report.pages);
                }
                Err(error) => {
                    job.state = "failed";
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

// A panic on the worker thread must not take the server down with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_out_of_range_settings_before_starting() {
        let jobs = Jobs::default();
        let request = |max_pages, limit| SimilarRequest {
            id: "a".repeat(64),
            max_pages,
            limit,
        };
        assert!(jobs.start(&Config::default(), request(0, 10)).is_err());
        assert!(jobs.start(&Config::default(), request(2, 0)).is_err());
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
