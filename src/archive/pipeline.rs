//! The collection loop: page through listings, fetch originals, and record decisions.

use std::collections::HashSet;

use anyhow::Result;
use reqwest::StatusCode;

use crate::{
    Config, Rejection,
    discovery::{Mode, Source, is_yandex, parse_page},
    storage::{self, Archive, Disposition, inspect},
    transport::{MAX_PAGE_BYTES, RequestKind, Transport, request},
};

use super::{Challenge, Evaluate, Outcome, Progress, Report, Stop};

pub(super) fn run(
    source: &Source,
    config: &Config,
    evaluator: Option<&Evaluate<'_>>,
    transport: &mut impl Transport,
    progress: &mut impl FnMut(Progress),
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    let mut output = Archive::open(&config.output, &source.url, config.offline)?;
    if let Some(seed) = &source.archive_seed {
        output.bind_seed(seed)?;
    }
    let result = collect(
        source,
        config,
        evaluator,
        transport,
        &mut output,
        progress,
        retry,
    );
    let finalized = output.finish();
    match (result, finalized) {
        (Ok(report), Ok(())) => Ok(report),
        (Ok(_), Err(error)) | (Err(error), Ok(())) => Err(error),
        (Err(error), Err(final_error)) => {
            Err(error.context(format!("also failed to finalize archive: {final_error:#}")))
        }
    }
}

fn collect(
    source: &Source,
    config: &Config,
    evaluator: Option<&Evaluate<'_>>,
    transport: &mut impl Transport,
    output: &mut Archive,
    progress: &mut impl FnMut(Progress),
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    let mut report = Report::new();
    let mut visited = HashSet::new();
    let mut candidates = HashSet::new();
    let mut page_url = source.page(0)?;
    let mut followed_next = false;
    for page_index in 0..config.max_pages {
        if config.interrupt.is_triggered() {
            report.stop = Stop::Interrupted;
            break;
        }
        if !visited.insert(page_url.clone()) {
            report.stop = Stop::RepeatedPage;
            break;
        }
        if transport.is_saved() {
            progress(Progress::ReadingSavedPage);
        } else {
            progress(Progress::FetchingPage {
                page: page_index + 1,
                max_pages: config.max_pages,
            });
        }
        let can_import = source.mode != Mode::Viewer && !transport.is_saved();
        let response = request(
            transport,
            &page_url,
            MAX_PAGE_BYTES,
            RequestKind::Listing,
            can_import,
            retry,
        )?;
        let html = String::from_utf8_lossy(&response.body);
        response.check()?;
        if response.url != page_url && !visited.insert(response.url.clone()) {
            report.stop = Stop::RepeatedPage;
            break;
        }
        let page = parse_page(source, &response.url, &html)?;
        report.pages += 1;
        let mut novel = false;
        let originals = page.originals.len();
        let attempted_before = report.attempted;
        let mut already_archived = 0;
        let mut remaining = false;
        let mut interrupted = false;
        for mut url in page.originals {
            url.set_fragment(None);
            if !candidates.insert(url.clone()) {
                report.duplicates += 1;
                continue;
            }
            novel = true;
            if output.seen_url(&url) {
                output.relate_known(&url)?;
                report.duplicates += 1;
                already_archived += 1;
                continue;
            }
            if report.attempted == config.limit {
                remaining = true;
                break;
            }
            if config.interrupt.is_triggered() {
                interrupted = true;
                break;
            }
            report.attempted += 1;
            progress(Progress::FetchingOriginal {
                attempt: report.attempted,
                limit: config.limit,
                saved: report.saved,
                review: report.review,
                unavailable: report.unavailable,
            });
            let downloaded = match request(
                transport,
                &url,
                config.max_image_mib * 1024 * 1024,
                RequestKind::Original,
                false,
                retry,
            ) {
                Ok(response) => {
                    if response.status == StatusCode::TOO_MANY_REQUESTS {
                        response.check()?;
                    }
                    response.check().map(|()| response.body)
                }
                Err(error) if error.is::<Challenge>() => return Err(error),
                Err(error) => Err(error),
            };
            let outcome = match downloaded {
                Ok(bytes) if output.seen_content(&bytes) => {
                    output.remember_duplicate(&url, &bytes)?;
                    Outcome::Duplicate
                }
                Ok(bytes) => match inspect(&bytes, &config.files) {
                    Ok(info) => {
                        let (status, notes, evaluation) =
                            decide(config, evaluator, &bytes, &info, &mut report)?;
                        if output.record(&url, &bytes, info, status, notes, evaluation)? {
                            match status {
                                Disposition::Keep => Outcome::Saved,
                                Disposition::Review => Outcome::Review,
                                Disposition::Discard => Outcome::Discarded,
                            }
                        } else {
                            Outcome::Duplicate
                        }
                    }
                    Err(error) => {
                        report.warn(format!(
                            "Original #{}, invalid image: {error:#}",
                            report.attempted
                        ));
                        Outcome::Unavailable
                    }
                },
                Err(error) => {
                    report.warn(format!(
                        "Original #{} unavailable: {error:#}",
                        report.attempted
                    ));
                    Outcome::Unavailable
                }
            };
            report.count(outcome);
            progress(Progress::OriginalDone {
                attempt: report.attempted,
                limit: config.limit,
                outcome,
            });
        }
        progress(Progress::PageProcessed {
            page: report.pages,
            originals,
            already_archived,
            attempted: report.attempted - attempted_before,
        });
        if interrupted {
            report.stop = Stop::Interrupted;
            break;
        }
        let next = page.next.filter(is_yandex);
        if transport.is_saved() {
            if !remaining {
                report.next_page = next;
            }
            report.stop = if report.attempted == config.limit {
                Stop::Limit
            } else {
                Stop::SavedPage
            };
            break;
        }
        if report.attempted == config.limit {
            report.stop = Stop::Limit;
            break;
        }
        if let Some(next) = next {
            followed_next = true;
            page_url = next;
        } else if !novel || followed_next || source.mode == Mode::Viewer {
            report.stop = Stop::Exhausted;
            break;
        } else if page_index + 1 < config.max_pages {
            page_url = source.page(page_index + 1)?;
        }
    }
    Ok(report)
}

fn decide(
    config: &Config,
    evaluator: Option<&Evaluate<'_>>,
    bytes: &[u8],
    info: &storage::Inspection,
    report: &mut Report,
) -> Result<(Disposition, Vec<String>, Option<serde_json::Value>)> {
    if !info.reasons.is_empty() {
        return Ok((disposition(config.nonconforming), Vec::new(), None));
    }
    let Some(evaluator) = evaluator else {
        return Ok((Disposition::Keep, Vec::new(), None));
    };
    match evaluator(bytes, info.mime) {
        Ok(result) => {
            let (status, notes) = if result.accepted {
                (Disposition::Keep, Vec::new())
            } else {
                (
                    disposition(config.evaluation_rejected),
                    vec!["evaluation rejected".into()],
                )
            };
            Ok((status, notes, Some(serde_json::to_value(result)?)))
        }
        Err(error) => {
            report.evaluation_failures += 1;
            let note = format!("evaluation failed: {error:#}");
            report.warn(note.clone());
            Ok((disposition(config.evaluation_failed), vec![note], None))
        }
    }
}

fn disposition(policy: Rejection) -> Disposition {
    match policy {
        Rejection::Review => Disposition::Review,
        Rejection::Discard => Disposition::Discard,
    }
}
