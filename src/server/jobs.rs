//! Background searches started from the served pages: similar images for an
//! archived image, or a new gallery from a search query.
//!
//! Searches are queued, never refused: one runs at a time, which keeps the
//! request rate to Yandex modest, and the next one starts automatically when
//! it ends. A queued search can be cancelled before it starts.

use std::{
    collections::VecDeque,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use anyhow::{Result, anyhow, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    Challenge, Config, Interrupt, Outcome, Progress, Stop, archive_similar,
    archive_with_challenge_retry, storage::Archive,
};

/// Searches that may wait in the queue at once. Each can hold an uploaded
/// picture in memory, so the queue is bounded.
const MAX_QUEUED: usize = 20;
/// Finished searches kept for the pages to show.
const HISTORY: usize = 20;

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
    /// Store an uploaded picture, then archive images similar to it. Used when
    /// the gallery is busy with another search, so the picture cannot be
    /// stored until this job's turn.
    Upload {
        seed: String,
        bytes: Arc<[u8]>,
        file_name: String,
    },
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
    /// Waiting for the searches ahead of it.
    #[default]
    Queued,
    Running,
    Done,
    /// Stopped while running, or cancelled while queued.
    Stopped,
    Failed,
}

impl JobState {
    fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// The state of one search, as the pages poll it.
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
    /// For a queued job, its place in line: 1 starts next.
    pub(super) position: usize,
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

/// A job and, until it starts, the work it will do.
struct Slot {
    job: Job,
    work: Option<(Config, Task)>,
    interrupt: Interrupt,
}

#[derive(Default)]
struct Queue {
    last_id: u64,
    /// Oldest first: finished jobs, then the running one, then queued ones.
    slots: VecDeque<Slot>,
}

impl Queue {
    fn running(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.job.state == JobState::Running)
    }

    fn queued(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| slot.job.state == JobState::Queued)
            .count()
    }

    fn get(&mut self, id: u64) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.job.id == id)
    }

    /// Jobs with queue positions filled in.
    fn snapshot(&self) -> Vec<Job> {
        let mut position = 0;
        self.slots
            .iter()
            .map(|slot| {
                let mut job = slot.job.clone();
                if job.state == JobState::Queued {
                    position += 1;
                    job.position = position;
                }
                job
            })
            .collect()
    }

    /// Forget the oldest finished jobs beyond [`HISTORY`].
    fn prune(&mut self) {
        let mut finished = self
            .slots
            .iter()
            .filter(|slot| !slot.job.state.active())
            .count();
        self.slots.retain(|slot| {
            let keep = slot.job.state.active() || finished <= HISTORY;
            if !keep {
                finished -= 1;
            }
            keep
        });
    }
}

/// Runs queued searches one at a time on a worker thread.
#[derive(Clone, Default)]
pub(super) struct Jobs {
    queue: Arc<Mutex<Queue>>,
    launch: Arc<Mutex<()>>,
}

impl Jobs {
    /// Hold this from choosing a gallery and writing its first files until
    /// the job is queued, so two requests cannot pick the same new folder or
    /// both pass [`Jobs::prepare`] when one place is left in the queue.
    pub(super) fn launching(&self) -> MutexGuard<'_, ()> {
        lock(&self.launch)
    }

    /// Every known job, oldest first.
    pub(super) fn list(&self) -> Vec<Job> {
        lock(&self.queue).snapshot()
    }

    /// The job a single-job view should show: the running one, else the next
    /// queued one, else the most recent.
    pub(super) fn latest(&self) -> Option<Job> {
        let jobs = self.list();
        jobs.iter()
            .find(|job| job.state == JobState::Running)
            .or_else(|| jobs.iter().find(|job| job.state == JobState::Queued))
            .or_else(|| jobs.last())
            .cloned()
    }

    /// Whether a queued or running job writes to `gallery`.
    pub(super) fn busy(&self, gallery: &str) -> bool {
        lock(&self.queue)
            .slots
            .iter()
            .any(|slot| slot.job.state.active() && slot.job.gallery == gallery)
    }

    /// Stop the job `id`, or the running job if `id` is `None`. A queued job
    /// is cancelled at once; a running one ends after the current download.
    pub(super) fn stop(&self, id: Option<u64>) -> bool {
        let mut queue = lock(&self.queue);
        let id = id.or_else(|| {
            queue
                .slots
                .iter()
                .find(|slot| slot.job.state == JobState::Running)
                .map(|slot| slot.job.id)
        });
        let Some(slot) = id.and_then(|id| queue.get(id)) else {
            return false;
        };
        match slot.job.state {
            JobState::Queued => {
                slot.job.state = JobState::Stopped;
                slot.work = None;
                queue.prune();
                true
            }
            JobState::Running => {
                slot.interrupt.trigger();
                slot.job.stopping = true;
                true
            }
            _ => false,
        }
    }

    /// Check the limits and that the queue has room, before any files are created.
    pub(super) fn prepare(&self, base: &Config, target: &Target) -> Result<Config> {
        let mut config = base.clone();
        config.output.clone_from(&target.dir);
        config.max_pages = target.max_pages;
        config.limit = target.limit;
        config.offline = true;
        config.interrupt = Interrupt::new();
        config.validate()?;
        ensure!(lock(&self.queue).queued() < MAX_QUEUED, FULL);
        Ok(config)
    }

    /// Queue a job; it starts right away if nothing else runs.
    pub(super) fn start(&self, config: Config, target: Target, task: Task) -> Result<Job> {
        let mut queue = lock(&self.queue);
        ensure!(queue.queued() < MAX_QUEUED, FULL);
        let (kind, seed, query) = match &task {
            Task::Similar { seed } | Task::Upload { seed, .. } => {
                (JobKind::Similar, seed.to_ascii_lowercase(), None)
            }
            Task::Search { query } => (JobKind::Search, String::new(), Some(query.clone())),
        };
        queue.last_id += 1;
        let id = queue.last_id;
        queue.slots.push_back(Slot {
            job: Job {
                id,
                kind,
                gallery: target.gallery,
                seed,
                query,
                max_pages: config.max_pages,
                limit: config.limit,
                ..Job::default()
            },
            interrupt: config.interrupt.clone(),
            work: Some((config, task)),
        });
        self.advance(&mut queue);
        Ok(queue
            .snapshot()
            .into_iter()
            .find(|job| job.id == id)
            .expect("the job was just queued"))
    }

    /// Start the next queued job unless one is running.
    fn advance(&self, queue: &mut Queue) {
        if queue.running() {
            return;
        }
        let Some(slot) = queue
            .slots
            .iter_mut()
            .find(|slot| slot.job.state == JobState::Queued)
        else {
            return;
        };
        let Some((config, task)) = slot.work.take() else {
            slot.job.state = JobState::Stopped;
            return self.advance(queue);
        };
        slot.job.state = JobState::Running;
        let id = slot.job.id;
        let jobs = self.clone();
        thread::spawn(move || {
            let result = run(&jobs, id, &config, task);
            let mut queue = lock(&jobs.queue);
            if let Some(slot) = queue.get(id) {
                finish(&mut slot.job, result);
            }
            queue.prune();
            jobs.advance(&mut queue);
        });
    }

    fn update(&self, id: u64, change: impl FnOnce(&mut Job)) {
        if let Some(slot) = lock(&self.queue).get(id) {
            change(&mut slot.job);
        }
    }
}

/// Do one job's work. A panic must not leave the job "running" and block
/// every later search.
fn run(jobs: &Jobs, id: u64, config: &Config, task: Task) -> Result<crate::Report> {
    let progress = |event| jobs.update(id, |job| record(job, event));
    panic::catch_unwind(AssertUnwindSafe(|| match task {
        Task::Similar { seed } => archive_similar(&seed, None, config, progress, |_| false),
        Task::Search { query } => archive_with_challenge_retry(&query, config, progress, |_| false),
        Task::Upload {
            seed,
            bytes,
            file_name,
        } => {
            let stored = Archive::import_image(&config.output, &bytes, &file_name, true)?;
            ensure!(
                stored == seed,
                "the uploaded picture was stored under another ID"
            );
            archive_similar(&seed, None, config, progress, |_| false)
        }
    }))
    .unwrap_or_else(|_| Err(anyhow!("the search stopped unexpectedly")))
}

fn finish(job: &mut Job, result: Result<crate::Report>) {
    match result {
        Ok(report) => {
            job.state = if report.stop == Stop::Interrupted {
                JobState::Stopped
            } else {
                JobState::Done
            };
            job.page = job.page.max(report.pages);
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

const FULL: &str = "too many searches are waiting; wait for some to finish or cancel one";

// A panic on another thread must not make every later request fail.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(max_pages: usize, limit: usize) -> Target {
        Target {
            dir: PathBuf::from("unused"),
            gallery: "g".into(),
            max_pages,
            limit,
        }
    }

    fn slot(id: u64, state: JobState) -> Slot {
        Slot {
            job: Job {
                id,
                state,
                gallery: format!("g{id}"),
                ..Job::default()
            },
            work: None,
            interrupt: Interrupt::new(),
        }
    }

    fn jobs_with(states: &[JobState]) -> Jobs {
        let jobs = Jobs::default();
        {
            let mut queue = lock(&jobs.queue);
            for (id, &state) in (1..).zip(states) {
                queue.slots.push_back(slot(id, state));
            }
            queue.last_id = states.len() as u64;
        }
        jobs
    }

    #[test]
    fn rejects_out_of_range_settings_before_starting() {
        let jobs = Jobs::default();
        assert!(jobs.prepare(&Config::default(), &target(0, 10)).is_err());
        assert!(jobs.prepare(&Config::default(), &target(2, 0)).is_err());
        let config = jobs.prepare(&Config::default(), &target(2, 5)).unwrap();
        assert_eq!((config.max_pages, config.limit), (2, 5));
        assert!(config.offline);
        assert!(jobs.latest().is_none());
        assert!(!jobs.stop(None));
    }

    #[test]
    fn queued_jobs_get_positions_and_the_running_one_is_latest() {
        use JobState::{Done, Queued, Running};
        let jobs = jobs_with(&[Done, Running, Queued, Queued]);
        let list = jobs.list();
        let positions: Vec<_> = list.iter().map(|job| job.position).collect();
        assert_eq!(positions, [0, 0, 1, 2]);
        assert_eq!(jobs.latest().map(|job| job.id), Some(2));
        assert!(jobs.busy("g3"));
        assert!(!jobs.busy("g1"));
    }

    #[test]
    fn stopping_cancels_a_queued_job_and_interrupts_a_running_one() {
        use JobState::{Queued, Running, Stopped};
        let jobs = jobs_with(&[Running, Queued, Queued]);
        assert!(jobs.stop(Some(3)));
        let list = jobs.list();
        assert_eq!(list[2].state, Stopped);
        assert_eq!(list[1].position, 1);
        assert!(!jobs.stop(Some(3)), "a cancelled job cannot stop again");
        assert!(jobs.stop(None));
        assert!(jobs.list()[0].stopping);
        assert!(lock(&jobs.queue).slots[0].interrupt.is_triggered());
        assert!(!jobs.stop(Some(99)));
    }

    #[test]
    fn the_queue_is_bounded() {
        let jobs = jobs_with(&[JobState::Running]);
        {
            let mut queue = lock(&jobs.queue);
            for id in 2..=(MAX_QUEUED as u64 + 1) {
                queue.slots.push_back(slot(id, JobState::Queued));
            }
        }
        let error = jobs.prepare(&Config::default(), &target(2, 5)).unwrap_err();
        assert_eq!(error.to_string(), FULL);
    }

    #[test]
    fn history_keeps_active_jobs_and_the_newest_finished_ones() {
        let jobs = Jobs::default();
        {
            let mut queue = lock(&jobs.queue);
            queue.slots.push_back(slot(1, JobState::Queued));
            for id in 2..=(HISTORY as u64 + 6) {
                queue.slots.push_back(slot(id, JobState::Done));
            }
            queue.prune();
            assert_eq!(queue.slots.len(), HISTORY + 1);
            assert_eq!(queue.slots[0].job.id, 1);
            assert_eq!(queue.slots[1].job.id, 7);
        }
    }

    #[test]
    fn a_failed_job_reports_its_error() {
        let mut job = Job::default();
        finish(&mut job, Err(anyhow!("network down")));
        assert_eq!(job.state, JobState::Failed);
        assert_eq!(job.error.as_deref(), Some("network down"));
        assert!(job.challenge.is_none());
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
