use std::path::PathBuf;

use super::{
    queue::{FULL, HISTORY, MAX_QUEUED, Slot},
    *,
};
use crate::Outcome;

fn prepare(jobs: &Jobs, max_pages: usize, limit: usize) -> Result<Config> {
    jobs.prepare(&Config::default(), Path::new("unused"), max_pages, limit)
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
    assert!(prepare(&jobs, 0, 10).is_err());
    assert!(prepare(&jobs, 2, 0).is_err());
    let config = prepare(&jobs, 2, 5).unwrap();
    assert_eq!((config.max_pages, config.limit), (2, 5));
    assert!(config.offline);
    assert!(jobs.list().is_empty());
    assert!(!jobs.stop(None));
}

#[test]
fn queued_jobs_get_positions_and_keep_their_gallery_busy() {
    use JobState::{Done, Queued, Running};
    let jobs = jobs_with(&[Done, Running, Queued, Queued]);
    let list = jobs.list();
    let positions: Vec<_> = list.iter().map(|job| job.position).collect();
    assert_eq!(positions, [0, 0, 1, 2]);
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
    let error = prepare(&jobs, 2, 5).unwrap_err();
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
    job.finish(Err(anyhow!("network down")));
    assert_eq!(job.state, JobState::Failed);
    assert_eq!(job.error.as_deref(), Some("network down"));
    assert!(job.challenge.is_none());
}

#[test]
fn progress_events_update_the_counts() {
    let mut job = Job::default();
    job.record(Progress::FetchingPage {
        page: 2,
        max_pages: 3,
    });
    job.record(Progress::OriginalDone {
        attempt: 1,
        limit: 5,
        outcome: Outcome::Saved,
    });
    job.record(Progress::PageProcessed {
        page: 2,
        originals: 4,
        already_archived: 2,
        attempted: 1,
    });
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
    let job = jobs.list()[0].clone();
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
    job.finish(Err(challenge().into()));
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
        slot.again = Some(Work {
            config,
            task: Task::Search {
                query: "fox".into(),
            },
        });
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
    job.finish(Err(challenge().into()));
    assert_eq!(job.state, JobState::Failed);
    assert!(job.can_retry);
    assert!(job.challenge.is_some());
}
