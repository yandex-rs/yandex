//! Background searches started from the served pages: similar images for an
//! archived image, or a new gallery from a search query.
//!
//! Searches are queued, never refused: one runs at a time, which keeps the
//! request rate to Yandex modest, and the next one starts automatically when
//! it ends. A queued search can be cancelled before it starts.
//!
//! When Yandex answers with a CAPTCHA, the running search pauses instead of
//! failing: the pages show the CAPTCHA link, and once it is solved in the
//! browser, Continue repeats the blocked request in the same HTTP session.
//! A failed search can be tried again with the same settings.

use std::{
    collections::VecDeque,
    panic::{self, AssertUnwindSafe},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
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
/// How long a search paused at a CAPTCHA waits for Continue before it fails.
/// The queue behind it waits too, so the pause is bounded.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30 * 60);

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
    /// Paused at a Yandex CAPTCHA until Continue or Stop.
    Verifying,
    Done,
    /// Stopped while running, or cancelled while queued.
    Stopped,
    Failed,
}

impl JobState {
    fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Running | Self::Verifying)
    }

    /// Holds the worker: running, or paused at a CAPTCHA.
    fn started(self) -> bool {
        matches!(self, Self::Running | Self::Verifying)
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
    /// How many times this search met a CAPTCHA.
    pub(super) verifications: usize,
    /// A failed search can be queued again with the same settings.
    pub(super) can_retry: bool,
}

/// A job and, until it starts, the work it will do.
struct Slot {
    job: Job,
    work: Option<(Config, Task)>,
    interrupt: Interrupt,
    /// The settings and task to queue again if the search fails.
    again: Option<(Config, Task)>,
    /// The answer to a CAPTCHA pause: `true` to continue, `false` to stop.
    answer: Option<bool>,
}

#[derive(Default)]
struct Queue {
    last_id: u64,
    /// Oldest first: finished jobs, then the running one, then queued ones.
    slots: VecDeque<Slot>,
}

impl Queue {
    fn running(&self) -> bool {
        self.slots.iter().any(|slot| slot.job.state.started())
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
    /// Wakes a search paused at a CAPTCHA when it gets an answer.
    answered: Arc<Condvar>,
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
            .find(|job| job.state.started())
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
                .find(|slot| slot.job.state.started())
                .map(|slot| slot.job.id)
        });
        let Some(slot) = id.and_then(|id| queue.get(id)) else {
            return false;
        };
        match slot.job.state {
            JobState::Queued => {
                slot.job.state = JobState::Stopped;
                slot.work = None;
                slot.again = None;
                queue.prune();
                true
            }
            JobState::Running | JobState::Verifying => {
                slot.interrupt.trigger();
                slot.job.stopping = true;
                slot.answer = Some(false);
                self.answered.notify_all();
                true
            }
            _ => false,
        }
    }

    /// Continue a search paused at a CAPTCHA: repeat the blocked request.
    pub(super) fn resume(&self, id: Option<u64>) -> bool {
        let mut queue = lock(&self.queue);
        let slot = match id {
            Some(id) => queue.get(id),
            None => queue
                .slots
                .iter_mut()
                .find(|slot| slot.job.state == JobState::Verifying),
        };
        let Some(slot) = slot.filter(|slot| slot.job.state == JobState::Verifying) else {
            return false;
        };
        slot.answer = Some(true);
        // Show it as running at once; the worker picks the answer up next.
        slot.job.state = JobState::Running;
        self.answered.notify_all();
        true
    }

    /// Queue a failed search again with its settings. The failed entry is
    /// replaced by the new one.
    pub(super) fn retry(&self, id: u64) -> Result<Job> {
        // The entry is removed before it is queued again; no other launch may
        // fill the last place in the queue in between.
        let _launching = self.launching();
        let (mut config, task, gallery) = {
            let mut queue = lock(&self.queue);
            let index = queue
                .slots
                .iter()
                .position(|slot| slot.job.id == id && slot.job.can_retry)
                .ok_or_else(|| anyhow!("this search cannot be tried again"))?;
            ensure!(queue.queued() < MAX_QUEUED, FULL);
            let slot = queue.slots.remove(index).expect("the index was just found");
            let (config, task) = slot.again.expect("a retryable job keeps its task");
            (config, task, slot.job.gallery)
        };
        config.interrupt = Interrupt::new();
        let target = Target {
            dir: config.output.clone(),
            gallery,
            max_pages: config.max_pages,
            limit: config.limit,
        };
        self.start(config, target, task)
    }

    /// Pause a running search at a CAPTCHA until it is continued, stopped, or
    /// [`VERIFY_TIMEOUT`] passes. Returns whether to repeat the request.
    fn verify(&self, id: u64, challenge: &Challenge) -> bool {
        let mut queue = lock(&self.queue);
        let Some(slot) = queue.get(id) else {
            return false;
        };
        if slot.interrupt.is_triggered() {
            return false;
        }
        slot.job.state = JobState::Verifying;
        slot.job.challenge = Some(challenge.url.to_string());
        slot.job.verifications += 1;
        slot.answer = None;
        let (mut queue, _) = self
            .answered
            .wait_timeout_while(queue, VERIFY_TIMEOUT, |queue| {
                queue.get(id).is_some_and(|slot| slot.answer.is_none())
            })
            .unwrap_or_else(PoisonError::into_inner);
        let Some(slot) = queue.get(id) else {
            return false;
        };
        let go = slot.answer.take() == Some(true) && !slot.interrupt.is_triggered();
        if go {
            slot.job.state = JobState::Running;
            slot.job.challenge = None;
        }
        go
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
        // An upload is stored when its search starts, so a retry only needs
        // the similar search; this also keeps the picture out of memory.
        let again = match &task {
            Task::Upload { seed, .. } => Task::Similar { seed: seed.clone() },
            task => task.clone(),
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
            again: Some((config.clone(), again)),
            work: Some((config, task)),
            answer: None,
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
                if !slot.job.can_retry {
                    slot.again = None;
                }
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
    let verify = |challenge: &Challenge| jobs.verify(id, challenge);
    panic::catch_unwind(AssertUnwindSafe(|| match task {
        Task::Similar { seed } => archive_similar(&seed, None, config, progress, verify),
        Task::Search { query } => archive_with_challenge_retry(&query, config, progress, verify),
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
            archive_similar(&seed, None, config, progress, verify)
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
            let challenge = error
                .downcast_ref::<Challenge>()
                .map(|challenge| challenge.url.to_string());
            // Stopped while paused at a CAPTCHA: a stop, not a failure.
            if job.stopping && challenge.is_some() {
                job.state = JobState::Stopped;
                job.challenge = None;
                return;
            }
            job.state = JobState::Failed;
            job.can_retry = true;
            job.error = Some(if challenge.is_some() {
                "Yandex asked for a CAPTCHA. Solve it in your browser, then try again.".into()
            } else {
                format!("{error:#}")
            });
            job.challenge = challenge;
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
            again: None,
            answer: None,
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

    fn challenge() -> Challenge {
        Challenge {
            url: "https://yandex.com/showcaptcha?state=fixture"
                .parse()
                .unwrap(),
            can_import_results: true,
        }
    }

    /// Pause job 1 at a CAPTCHA on another thread, as the worker does.
    fn paused(jobs: &Jobs) -> thread::JoinHandle<bool> {
        let worker = jobs.clone();
        let handle = thread::spawn(move || worker.verify(1, &challenge()));
        while jobs.list()[0].state != JobState::Verifying {
            thread::yield_now();
        }
        handle
    }

    #[test]
    fn a_captcha_pauses_the_search_until_continue() {
        let jobs = jobs_with(&[JobState::Running, JobState::Queued]);
        let handle = paused(&jobs);
        let job = jobs.latest().unwrap();
        assert_eq!(job.id, 1);
        assert_eq!(job.verifications, 1);
        assert!(job.challenge.as_deref().unwrap().contains("showcaptcha"));
        assert!(jobs.busy("g1"));
        assert!(
            lock(&jobs.queue).running(),
            "the queue waits behind a pause"
        );
        assert!(!jobs.resume(Some(2)), "only a paused search continues");
        assert!(jobs.resume(None));
        assert!(handle.join().unwrap());
        let job = &jobs.list()[0];
        assert_eq!(job.state, JobState::Running);
        assert!(job.challenge.is_none());
        assert!(!jobs.resume(Some(1)));
    }

    #[test]
    fn stopping_a_paused_search_stops_it_without_a_failure() {
        let jobs = jobs_with(&[JobState::Running]);
        let handle = paused(&jobs);
        assert!(jobs.stop(Some(1)));
        assert!(!handle.join().unwrap());
        let mut job = jobs.list()[0].clone();
        finish(&mut job, Err(challenge().into()));
        assert_eq!(job.state, JobState::Stopped);
        assert!(job.error.is_none() && !job.can_retry);
    }

    #[test]
    fn a_failed_search_can_be_tried_again_once() {
        let jobs = jobs_with(&[JobState::Running, JobState::Failed]);
        {
            let mut queue = lock(&jobs.queue);
            let slot = queue.get(2).unwrap();
            let config = Config {
                output: PathBuf::from("g2-dir"),
                max_pages: 3,
                ..Config::default()
            };
            slot.job.can_retry = true;
            slot.again = Some((
                config,
                Task::Search {
                    query: "fox".into(),
                },
            ));
        }
        assert!(jobs.retry(1).is_err(), "a running search is not retried");
        let job = jobs.retry(2).unwrap();
        assert_eq!((job.id, job.state, job.position), (3, JobState::Queued, 1));
        assert_eq!((job.gallery.as_str(), job.max_pages), ("g2", 3));
        assert_eq!(job.query.as_deref(), Some("fox"));
        assert_eq!(jobs.list().len(), 2, "the failed entry is replaced");
        assert!(jobs.retry(2).is_err());
    }

    #[test]
    fn a_captcha_failure_can_be_retried() {
        let mut job = Job::default();
        finish(&mut job, Err(challenge().into()));
        assert_eq!(job.state, JobState::Failed);
        assert!(job.can_retry);
        assert!(job.challenge.is_some());
    }
}
