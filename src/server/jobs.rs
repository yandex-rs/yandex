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

mod job;
mod queue;

use std::{
    panic::{self, AssertUnwindSafe},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, ensure};

pub(super) use self::{job::Job, queue::Task};
use self::{
    job::JobState,
    queue::{Queue, Work},
};
use crate::{
    Challenge, Config, Interrupt, Observer, Progress, Report, archive, archive_similar,
    storage::Archive,
};

/// How long a search paused at a CAPTCHA waits for Continue before it fails.
/// The queue behind it waits too, so the pause is bounded.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(30 * 60);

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
        let id = id.or_else(|| queue.first(JobState::started).map(|slot| slot.job.id));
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
        let slot = queue
            .first(|state| state == JobState::Verifying)
            .filter(|slot| id.is_none_or(|id| slot.job.id == id));
        let Some(slot) = slot else {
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
        let (gallery, mut work) = {
            let mut queue = lock(&self.queue);
            let index = queue
                .slots
                .iter()
                .position(|slot| slot.job.id == id && slot.job.can_retry)
                .context("this search cannot be tried again")?;
            queue.ensure_room()?;
            let slot = queue.slots.remove(index).expect("the index was just found");
            let work = slot.again.expect("a retryable job keeps its work");
            (slot.job.gallery, work)
        };
        work.config.interrupt = Interrupt::new();
        self.start(gallery, work.config, work.task)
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

    /// The settings for a search into `dir`. Checks the limits and that the
    /// queue has room, before any files are created.
    pub(super) fn prepare(
        &self,
        base: &Config,
        dir: &Path,
        max_pages: usize,
        limit: usize,
    ) -> Result<Config> {
        let config = Config {
            output: dir.to_owned(),
            max_pages,
            limit,
            offline: true,
            interrupt: Interrupt::new(),
            ..base.clone()
        };
        config.validate()?;
        lock(&self.queue).ensure_room()?;
        Ok(config)
    }

    /// Queue a job for `gallery`; it starts right away if nothing else runs.
    pub(super) fn start(&self, gallery: String, config: Config, task: Task) -> Result<Job> {
        let mut queue = lock(&self.queue);
        queue.ensure_room()?;
        let id = queue.push(gallery, Work { config, task });
        self.advance(&mut queue);
        queue
            .snapshot()
            .into_iter()
            .find(|job| job.id == id)
            .context("the search was not queued")
    }

    /// Start the next queued job unless one is running.
    fn advance(&self, queue: &mut Queue) {
        if queue.running() {
            return;
        }
        let Some(slot) = queue.first(|state| state == JobState::Queued) else {
            return;
        };
        let Some(work) = slot.work.take() else {
            slot.job.state = JobState::Stopped;
            return self.advance(queue);
        };
        slot.job.state = JobState::Running;
        let id = slot.job.id;
        let jobs = self.clone();
        thread::spawn(move || {
            let result = run(&jobs, id, work);
            let mut queue = lock(&jobs.queue);
            if let Some(slot) = queue.get(id) {
                slot.job.finish(result);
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

/// Shows a running search to the pages, and pauses it at a CAPTCHA.
struct JobObserver<'a> {
    jobs: &'a Jobs,
    id: u64,
}

impl Observer for JobObserver<'_> {
    fn progress(&mut self, event: Progress) {
        self.jobs.update(self.id, |job| job.record(event));
    }

    fn retry_challenge(&mut self, challenge: &Challenge) -> bool {
        self.jobs.verify(self.id, challenge)
    }
}

/// Do one job's work. A panic must not leave the job "running" and block
/// every later search.
fn run(jobs: &Jobs, id: u64, Work { config, task }: Work) -> Result<Report> {
    let mut observer = JobObserver { jobs, id };
    panic::catch_unwind(AssertUnwindSafe(|| match task {
        Task::Similar { seed } => archive_similar(&seed, None, &config, &mut observer),
        Task::Search { query } => archive(&query, &config, &mut observer),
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
            archive_similar(&seed, None, &config, &mut observer)
        }
    }))
    .unwrap_or_else(|_| Err(anyhow!("the search stopped unexpectedly")))
}

// A panic on another thread must not make every later request fail.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
