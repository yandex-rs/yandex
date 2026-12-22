//! The collection loop: page through listings, fetch originals, and record decisions.

use std::collections::HashSet;

use anyhow::{Error, Result};
use reqwest::StatusCode;
use url::Url;

use super::{Report, Stop};
use crate::{
    Challenge, Config, Observer, Outcome, Progress, Rejection,
    discovery::{Mode, Source, is_yandex, parse_page},
    evaluation::Evaluation,
    storage::{Archive, Decision, Disposition, Inspection, inspect},
    transport::{Request, Response, Transport, fetch},
};

pub(super) type Evaluate<'a> = dyn Fn(&[u8], &str) -> Result<Evaluation> + 'a;

/// Everything that defines one run.
pub(super) struct Run<'a> {
    pub(super) source: &'a Source,
    /// The archived image to link the results to.
    pub(super) seed: Option<&'a str>,
    pub(super) config: &'a Config,
    pub(super) evaluate: Option<&'a Evaluate<'a>>,
}

impl Run<'_> {
    /// Collect results, then finalize the archive even if collecting failed.
    pub(super) fn execute(
        &self,
        transport: &mut impl Transport,
        observer: &mut impl Observer,
    ) -> Result<Report> {
        let mut archive =
            Archive::open(&self.config.output, &self.source.url, self.config.offline)?;
        if let Some(seed) = self.seed {
            archive.bind_seed(seed)?;
        }
        let mut collector = Collector {
            run: self,
            transport,
            observer,
            archive: &mut archive,
            report: Report::new(),
            candidates: HashSet::new(),
        };
        let collected = collector.collect();
        let mut report = collector.report;
        match (collected, archive.finish()) {
            (Ok(stop), Ok(())) => {
                report.stop = stop;
                Ok(report)
            }
            (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
            (Err(error), Err(final_error)) => {
                Err(error.context(format!("also failed to finalize archive: {final_error:#}")))
            }
        }
    }
}

/// How far a page's originals were processed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PageEnd {
    Complete,
    /// The attempt limit was reached with originals left on the page.
    Limit,
    Interrupted,
}

struct Collector<'a, T, O> {
    run: &'a Run<'a>,
    transport: &'a mut T,
    observer: &'a mut O,
    archive: &'a mut Archive,
    report: Report,
    /// Every original URL met in this run.
    candidates: HashSet<Url>,
}

impl<T: Transport, O: Observer> Collector<'_, T, O> {
    fn collect(&mut self) -> Result<Stop> {
        let Run { source, config, .. } = *self.run;
        let mut visited = HashSet::new();
        let mut page_url = source.page(0)?;
        let mut followed_next = false;
        for number in 1..=config.max_pages {
            if config.interrupt.is_triggered() {
                return Ok(Stop::Interrupted);
            }
            if !visited.insert(page_url.clone()) {
                return Ok(Stop::RepeatedPage);
            }
            let response = self.fetch_listing(&page_url, number)?;
            if response.url != page_url && !visited.insert(response.url.clone()) {
                return Ok(Stop::RepeatedPage);
            }
            let page = parse_page(source, &response.url, &response.text())?;
            self.report.pages += 1;
            let known = self.candidates.len();
            let end = self.process_page(page.originals)?;
            let novel = self.candidates.len() > known;
            if end == PageEnd::Interrupted {
                return Ok(Stop::Interrupted);
            }
            let next = page.next.filter(is_yandex);
            let limited = self.report.attempted == config.limit;
            if self.transport.is_saved() {
                // Do not suggest skipping originals that were not processed.
                if end == PageEnd::Complete {
                    self.report.next_page = next;
                }
                return Ok(if limited {
                    Stop::Limit
                } else {
                    Stop::SavedPage
                });
            }
            if limited {
                return Ok(Stop::Limit);
            }
            if let Some(next) = next {
                followed_next = true;
                page_url = next;
            } else if !novel || followed_next || source.mode == Mode::Viewer {
                return Ok(Stop::Exhausted);
            } else if number < config.max_pages {
                page_url = source.page(number)?;
            }
        }
        Ok(Stop::PageLimit)
    }

    fn fetch_listing(&mut self, url: &Url, page: usize) -> Result<Response> {
        let saved = self.transport.is_saved();
        self.observer.progress(if saved {
            Progress::ReadingSavedPage
        } else {
            Progress::FetchingPage {
                page,
                max_pages: self.run.config.max_pages,
            }
        });
        let can_import = self.run.source.mode != Mode::Viewer && !saved;
        let response = fetch(
            self.transport,
            &Request::Listing(url),
            can_import,
            self.observer,
        )?;
        response.check()?;
        Ok(response)
    }

    fn process_page(&mut self, originals: Vec<Url>) -> Result<PageEnd> {
        let Config {
            limit, interrupt, ..
        } = self.run.config;
        let found = originals.len();
        let attempted_before = self.report.attempted;
        let mut already_archived = 0;
        let mut end = PageEnd::Complete;
        for mut url in originals {
            url.set_fragment(None);
            if !self.candidates.insert(url.clone()) {
                self.report.count(Outcome::Duplicate);
                continue;
            }
            if self.archive.seen_url(&url) {
                self.archive.relate_known(&url)?;
                self.report.count(Outcome::Duplicate);
                already_archived += 1;
                continue;
            }
            if self.report.attempted == *limit {
                end = PageEnd::Limit;
                break;
            }
            if interrupt.is_triggered() {
                end = PageEnd::Interrupted;
                break;
            }
            self.report.attempted += 1;
            let attempt = self.report.attempted;
            self.observer.progress(Progress::FetchingOriginal {
                attempt,
                limit: *limit,
            });
            let outcome = self.process_original(&url)?;
            self.report.count(outcome);
            self.observer.progress(Progress::OriginalDone {
                attempt,
                limit: *limit,
                outcome,
            });
        }
        self.observer.progress(Progress::PageProcessed {
            page: self.report.pages,
            originals: found,
            already_archived,
            attempted: self.report.attempted - attempted_before,
        });
        Ok(end)
    }

    /// Download one original and record what becomes of it. A challenge or a
    /// rate limit ends the run; any other failed download is only counted.
    fn process_original(&mut self, url: &Url) -> Result<Outcome> {
        let request = Request::Original {
            url,
            max: self.run.config.max_image_bytes(),
        };
        let response = match fetch(self.transport, &request, false, self.observer) {
            Err(error) if !error.is::<Challenge>() => {
                return Ok(self.unavailable(" unavailable", &error));
            }
            response => response?,
        };
        if let Err(error) = response.check() {
            if response.status == StatusCode::TOO_MANY_REQUESTS {
                return Err(error);
            }
            return Ok(self.unavailable(" unavailable", &error));
        }
        let bytes = response.body;
        if self.archive.seen_content(&bytes) {
            self.archive.remember_duplicate(url, &bytes)?;
            return Ok(Outcome::Duplicate);
        }
        let info = match inspect(&bytes, &self.run.config.files) {
            Ok(info) => info,
            Err(error) => return Ok(self.unavailable(", invalid image", &error)),
        };
        let decision = self.decide(&bytes, &info)?;
        let status = decision.status;
        if !self.archive.record(url, &bytes, info, decision)? {
            return Ok(Outcome::Duplicate);
        }
        Ok(match status {
            Disposition::Keep => Outcome::Saved,
            Disposition::Review => Outcome::Review,
            Disposition::Discard => Outcome::Discarded,
        })
    }

    fn unavailable(&mut self, problem: &str, error: &Error) -> Outcome {
        self.report.warn(format!(
            "Original #{}{problem}: {error:#}",
            self.report.attempted
        ));
        Outcome::Unavailable
    }

    /// Apply the file rules, then the optional evaluation.
    fn decide(&mut self, bytes: &[u8], info: &Inspection) -> Result<Decision> {
        let config = self.run.config;
        if !info.reasons.is_empty() {
            return Ok(disposition(config.nonconforming).into());
        }
        let Some(evaluate) = self.run.evaluate else {
            return Ok(Disposition::Keep.into());
        };
        Ok(match evaluate(bytes, info.format.mime()) {
            Ok(evaluation) => {
                let mut decision = if evaluation.accepted {
                    Decision::from(Disposition::Keep)
                } else {
                    Decision::from(disposition(config.evaluation_rejected))
                        .with_note("evaluation rejected")
                };
                decision.evaluation = Some(serde_json::to_value(evaluation)?);
                decision
            }
            Err(error) => {
                let note = format!("evaluation failed: {error:#}");
                self.report.evaluation_failures += 1;
                self.report.warn(note.clone());
                Decision::from(disposition(config.evaluation_failed)).with_note(note)
            }
        })
    }
}

fn disposition(policy: Rejection) -> Disposition {
    match policy {
        Rejection::Review => Disposition::Review,
        Rejection::Discard => Disposition::Discard,
    }
}
