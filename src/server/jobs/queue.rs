//! The searches waiting, running, and recently finished.

use std::{collections::VecDeque, sync::Arc};

use anyhow::{Result, ensure};

use super::job::{Job, JobKind, JobState};
use crate::{Config, Interrupt};

/// Searches that may wait in the queue at once. Each can hold an uploaded
/// picture in memory, so the queue is bounded.
pub(super) const MAX_QUEUED: usize = 20;
/// Finished searches kept for the pages to show.
pub(super) const HISTORY: usize = 20;
pub(super) const FULL: &str =
    "too many searches are waiting; wait for some to finish or cancel one";

/// What a background job does.
#[derive(Debug, Clone)]
pub(crate) enum Task {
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

/// A task with the settings to run it: where it writes and how much it may fetch.
pub(super) struct Work {
    pub(super) config: Config,
    pub(super) task: Task,
}

/// A job and, until it starts, the work it will do.
pub(super) struct Slot {
    pub(super) job: Job,
    pub(super) work: Option<Work>,
    pub(super) interrupt: Interrupt,
    /// The work to queue again if the search fails.
    pub(super) again: Option<Work>,
    /// The answer to a CAPTCHA pause: `true` to continue, `false` to stop.
    pub(super) answer: Option<bool>,
}

#[derive(Default)]
pub(super) struct Queue {
    pub(super) last_id: u64,
    /// Oldest first: finished jobs, then the running one, then queued ones.
    pub(super) slots: VecDeque<Slot>,
}

impl Queue {
    pub(super) fn get(&mut self, id: u64) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| slot.job.id == id)
    }

    /// The oldest job in a state that `matches`.
    pub(super) fn first(&mut self, matches: impl Fn(JobState) -> bool) -> Option<&mut Slot> {
        self.slots.iter_mut().find(|slot| matches(slot.job.state))
    }

    pub(super) fn running(&self) -> bool {
        self.slots.iter().any(|slot| slot.job.state.started())
    }

    pub(super) fn ensure_room(&self) -> Result<()> {
        let queued = self
            .slots
            .iter()
            .filter(|slot| slot.job.state == JobState::Queued)
            .count();
        ensure!(queued < MAX_QUEUED, FULL);
        Ok(())
    }

    /// Add a job at the end of the line and return its ID.
    pub(super) fn push(&mut self, gallery: String, work: Work) -> u64 {
        let Work { config, task } = work;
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
        self.last_id += 1;
        self.slots.push_back(Slot {
            job: Job {
                id: self.last_id,
                kind,
                gallery,
                seed,
                query,
                max_pages: config.max_pages,
                limit: config.limit,
                ..Job::default()
            },
            interrupt: config.interrupt.clone(),
            again: Some(Work {
                config: config.clone(),
                task: again,
            }),
            work: Some(Work { config, task }),
            answer: None,
        });
        self.last_id
    }

    /// Jobs with queue positions filled in.
    pub(super) fn snapshot(&self) -> Vec<Job> {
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
    pub(super) fn prune(&mut self) {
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
