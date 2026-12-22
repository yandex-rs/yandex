use std::{collections::VecDeque, fs, io::Cursor, path::PathBuf};

use anyhow::bail;
use image::{ImageFormat, Rgb, RgbImage};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tempfile::TempDir;
use url::Url;

use super::{pipeline::Evaluate, similar::search_similar, *};
use crate::{
    Challenge, Outcome, Progress, Rejection,
    evaluation::Evaluation,
    transport::{MAX_CHALLENGE_RETRIES, Request, Response},
};

const ORIGINAL: &str = "https://origin.example/original";
const MIRROR: &str = "https://mirror.example/copy";
const SECOND: &str = "https://origin.example/second";
const THIRD: &str = "https://origin.example/third";
const THUMBNAIL: &str = "https://thumb.example/preview.jpg";
const IMAGE_MIB: usize = 3;

fn run_with(
    source: &Source,
    config: &Config,
    evaluate: Option<&Evaluate<'_>>,
    transport: &mut impl Transport,
    observer: &mut impl Observer,
) -> Result<Report> {
    let run = Run {
        source,
        seed: None,
        config,
        evaluate,
    };
    run.execute(transport, observer)
}

fn run(
    source: &Source,
    config: &Config,
    evaluate: Option<&Evaluate<'_>>,
    transport: &mut impl Transport,
) -> Result<Report> {
    run_with(source, config, evaluate, transport, &mut ())
}

/// An observer that calls `on_event`.
struct OnEvent<F>(F);

impl<F: FnMut(Progress)> Observer for OnEvent<F> {
    fn progress(&mut self, event: Progress) {
        (self.0)(event);
    }
}

/// An observer that asks `decide` whether to retry a challenge.
struct OnChallenge<F>(F);

impl<F: FnMut(&Challenge) -> bool> Observer for OnChallenge<F> {
    fn retry_challenge(&mut self, challenge: &Challenge) -> bool {
        (self.0)(challenge)
    }
}

struct Exchange {
    requested: Url,
    listing: bool,
    response: Response,
}

impl Exchange {
    fn ok(requested: Url, listing: bool, body: impl Into<Vec<u8>>) -> Self {
        Self {
            response: Response {
                url: requested.clone(),
                status: StatusCode::OK,
                retry_after: None,
                body: body.into(),
            },
            requested,
            listing,
        }
    }
}

struct MockTransport(VecDeque<Exchange>);

impl MockTransport {
    fn new(exchanges: impl IntoIterator<Item = Exchange>) -> Self {
        Self(exchanges.into_iter().collect())
    }

    fn assert_done(&self) {
        assert!(self.0.is_empty(), "mock requests left: {}", self.0.len());
    }
}

impl Transport for MockTransport {
    fn send(&mut self, request: &Request<'_>) -> Result<Response> {
        let (url, listing) = match *request {
            Request::Listing(url) => (url, true),
            Request::Original { url, max } => {
                assert_eq!(max, IMAGE_MIB * 1024 * 1024);
                (url, false)
            }
            Request::Upload { url, image, .. } => {
                assert!(!image.is_empty());
                (url, true)
            }
        };
        let next = self
            .0
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected request: {url}"));
        assert_eq!(*url, next.requested);
        assert_eq!(listing, next.listing);
        Ok(next.response)
    }
}

fn setup() -> (TempDir, Config, Source) {
    let temp = tempfile::tempdir().unwrap();
    let config = Config {
        output: temp.path().join("archive"),
        max_image_mib: IMAGE_MIB,
        max_pages: 4,
        offline: true,
        ..Config::default()
    };
    let source = Source::parse("macro garden", &config.domain, &config.search).unwrap();
    (temp, config, source)
}

fn listing(urls: &[&str], next: Option<&str>) -> String {
    let mut html = String::from("<!doctype html><html><body>");
    if urls.is_empty() {
        html.push_str(
            r#"<script type="application/json">{"initialState":{"serpList":{"isEmptyPage":true}}}</script>"#,
        );
    }
    for url in urls {
        let bem = json!({
            "serp-item": {
                "img_href": url,
                "thumb": { "url": THUMBNAIL },
            },
        });
        html.push_str(&format!(
            "<div class='serp-item' data-bem='{bem}'><img src='{THUMBNAIL}'></div>"
        ));
    }
    if let Some(next) = next {
        let href = next.replace('&', "&amp;");
        html.push_str(&format!("<a rel='next' href='{href}'>Next</a>"));
    }
    html.push_str("</body></html>");
    html
}

fn page(source: &Source, number: usize, urls: &[&str], next: Option<&Url>) -> Exchange {
    Exchange::ok(
        source.page(number).unwrap(),
        true,
        listing(urls, next.map(Url::as_str)),
    )
}

fn media(url: &str, body: &[u8]) -> Exchange {
    Exchange::ok(Url::parse(url).unwrap(), false, body)
}

fn png(width: u32, height: u32, color: [u8; 3]) -> Vec<u8> {
    let mut output = Cursor::new(Vec::new());
    RgbImage::from_pixel(width, height, Rgb(color))
        .write_to(&mut output, ImageFormat::Png)
        .unwrap();
    let mut bytes = output.into_inner();
    // A PNG tEXt chunk (length + data + CRC) inserted before the final IEND.
    // Comparing with these input bytes detects a lossy metadata round trip even
    // when a re-encoded image still has identical dimensions and pixel colors.
    let text_chunk = b"\0\0\0\x20tEXtDescription\0original image bytes\x05\x82\xb7E";
    bytes.splice(
        bytes.len() - 12..bytes.len() - 12,
        text_chunk.iter().copied(),
    );
    bytes
}

fn image_files(config: &Config) -> Vec<PathBuf> {
    fn collect(dir: &std::path::Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "png") {
                files.push(path);
            }
        }
    }

    let mut files = Vec::new();
    collect(&config.output, &mut files);
    files.sort();
    files
}

fn indexed_entries(config: &Config) -> Vec<Value> {
    let index: Value =
        serde_json::from_slice(&fs::read(config.output.join("index.json")).unwrap()).unwrap();
    index["entries"].as_array().unwrap().clone()
}

#[test]
fn search_follows_next_page_and_preserves_full_resolution_originals() {
    let (_temp, config, source) = setup();
    let original = png(640, 360, [10, 20, 30]);
    let second = png(128, 96, [11, 22, 33]);
    let next = source.page(7).unwrap();
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &original),
        page(&source, 1, &[SECOND], Some(&next)),
        media(SECOND, &second),
        page(&source, 7, &[], None),
    ]);

    let report = run(&source, &config, None, &mut transport).unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::Exhausted);
    assert_eq!((report.pages, report.attempted, report.saved), (3, 2, 2));
    assert!(report.warnings.is_empty());
    let files = image_files(&config);
    assert_eq!(files.len(), 2);
    let saved: Vec<_> = files.iter().map(|path| fs::read(path).unwrap()).collect();
    assert!(saved.contains(&original));
    assert!(saved.contains(&second));
    let entries = indexed_entries(&config);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["url"], ORIGINAL);
    assert_eq!(entries[0]["width"], 640);
    assert_eq!(entries[0]["height"], 360);
    assert_eq!(entries[0]["mime"], "image/png");
}

#[test]
fn deduplicates_urls_and_bytes_across_pages_and_runs() {
    let (_temp, mut config, source) = setup();
    config.max_pages = 2;
    let original = png(64, 48, [10, 20, 30]);
    let fragment = format!("{ORIGINAL}#different-fragment");
    let mut first = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &original),
        page(&source, 1, &[&fragment, MIRROR], None),
        media(MIRROR, &original),
    ]);

    let report = run(&source, &config, None, &mut first).unwrap();

    first.assert_done();
    assert_eq!(
        (report.attempted, report.saved, report.duplicates),
        (2, 1, 2)
    );
    let before = image_files(&config);
    let index_before = indexed_entries(&config);
    assert_eq!(before.len(), 1);
    assert_eq!(index_before.len(), 1);
    assert_eq!(fs::read(&before[0]).unwrap(), original);

    // A previously archived URL needs no GET; a new URL with the same bytes
    // still needs to be fetched, then matches the hash persisted in the index.
    let mut rerun = MockTransport::new([
        page(&source, 0, &[ORIGINAL, MIRROR, SECOND], None),
        media(SECOND, &original),
        page(&source, 1, &[], None),
    ]);
    let report = run(&source, &config, None, &mut rerun).unwrap();

    rerun.assert_done();
    assert_eq!(
        (report.attempted, report.saved, report.duplicates),
        (1, 0, 3)
    );
    assert_eq!(image_files(&config), before);
    assert_eq!(indexed_entries(&config), index_before);
    assert_eq!(fs::read(&before[0]).unwrap(), original);
}

#[test]
fn local_dimensions_route_nonconforming_original_to_review() {
    let (_temp, mut config, source) = setup();
    config.files.min_width = Some(100);
    let large = png(128, 96, [1, 2, 3]);
    let small = png(64, 96, [1, 2, 3]);
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL, SECOND], None),
        media(ORIGINAL, &large),
        media(SECOND, &small),
        page(&source, 1, &[], None),
    ]);

    let report = run(&source, &config, None, &mut transport).unwrap();

    transport.assert_done();
    assert_eq!((report.saved, report.review, report.discarded), (1, 1, 0));
    assert_eq!(report.unavailable, 0);
    let entries = indexed_entries(&config);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["status"], "keep");
    assert_eq!(entries[1]["status"], "review");
    assert_eq!(
        entries[1]["reasons"],
        json!(["width 64 is below minimum 100"])
    );
    let kept = entries[0]["path"].as_str().unwrap();
    let reviewed = entries[1]["path"].as_str().unwrap();
    assert!(kept.starts_with("images/"));
    assert!(reviewed.starts_with("review/"));
    assert_eq!(fs::read(config.output.join(kept)).unwrap(), large);
    assert_eq!(fs::read(config.output.join(reviewed)).unwrap(), small);
}

#[test]
fn evaluation_rejection_and_failure_have_independent_policies() {
    use crate::evaluation::{EvaluationAnswer, Provider};

    let (_temp, mut config, source) = setup();
    config.evaluation_rejected = Rejection::Discard;
    config.evaluation_failed = Rejection::Review;
    let rejected = png(64, 48, [1, 2, 3]);
    let failed = png(64, 48, [4, 5, 6]);
    let evaluator = |bytes: &[u8], mime: &str| {
        assert_eq!(mime, "image/png");
        if bytes == rejected {
            Ok(Evaluation {
                provider: Provider::OpenRouter,
                model: "mock".into(),
                answer: EvaluationAnswer::Binary(false),
                accepted: false,
            })
        } else {
            assert_eq!(bytes, failed);
            bail!("mock evaluator timeout")
        }
    };
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL, SECOND], None),
        media(ORIGINAL, &rejected),
        media(SECOND, &failed),
        page(&source, 1, &[], None),
    ]);
    let report = run(&source, &config, Some(&evaluator), &mut transport).unwrap();
    transport.assert_done();
    assert_eq!(
        (report.discarded, report.review, report.evaluation_failures),
        (1, 1, 1)
    );
    let entries = indexed_entries(&config);
    assert_eq!(entries[0]["status"], "discard");
    assert!(entries[0]["path"].is_null());
    assert_eq!(entries[0]["evaluation"]["answer"], false);
    assert_eq!(entries[1]["status"], "review");
    assert!(entries[1]["evaluation"].is_null());
    let path = config.output.join(entries[1]["path"].as_str().unwrap());
    assert_eq!(fs::read(path).unwrap(), failed);
}

#[test]
fn attempt_limit_counts_unavailable_originals_and_stops_mid_page() {
    let (_temp, mut config, source) = setup();
    config.limit = 1;
    let mut unavailable = media(ORIGINAL, b"");
    unavailable.response.status = StatusCode::NOT_FOUND;
    let mut transport =
        MockTransport::new([page(&source, 0, &[ORIGINAL, SECOND], None), unavailable]);

    let report = run(&source, &config, None, &mut transport).unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::Limit);
    assert_eq!((report.pages, report.attempted, report.saved), (1, 1, 0));
    assert_eq!(report.unavailable, 1);
    assert!(report.warnings[0].contains("404"));
}

#[test]
fn page_limit_stops_before_the_next_listing_request() {
    let (_temp, mut config, source) = setup();
    config.max_pages = 1;
    let next = source.page(1).unwrap();
    let original = png(64, 48, [1, 2, 3]);
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], Some(&next)),
        media(ORIGINAL, &original),
    ]);

    let report = run(&source, &config, None, &mut transport).unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::PageLimit);
    assert_eq!((report.pages, report.attempted, report.saved), (1, 1, 1));
}

#[test]
fn challenge_on_second_page_preserves_and_checkpoints_first_page() {
    let (_temp, config, source) = setup();
    let original = png(64, 48, [1, 2, 3]);
    let mut challenge = page(&source, 1, &[], None);
    let challenge_url = source.url.join("/showcaptcha?key=fixture%2Fvalue").unwrap();
    challenge.response.url = challenge_url.clone();
    challenge.response.status = StatusCode::FORBIDDEN;
    challenge.response.body.clear();
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &original),
        challenge,
    ]);

    let mut events = Vec::new();
    let error = run_with(
        &source,
        &config,
        None,
        &mut transport,
        &mut OnEvent(|event| events.push(event)),
    )
    .unwrap_err();

    transport.assert_done();
    assert_eq!(
        error.downcast_ref::<Challenge>().unwrap().url,
        challenge_url
    );
    assert!(error.to_string().contains(challenge_url.as_str()));
    assert_eq!(
        events,
        [
            Progress::FetchingPage {
                page: 1,
                max_pages: config.max_pages
            },
            Progress::FetchingOriginal {
                attempt: 1,
                limit: config.limit,
            },
            Progress::OriginalDone {
                attempt: 1,
                limit: config.limit,
                outcome: Outcome::Saved,
            },
            Progress::PageProcessed {
                page: 1,
                originals: 1,
                already_archived: 0,
                attempted: 1,
            },
            Progress::FetchingPage {
                page: 2,
                max_pages: config.max_pages
            },
        ]
    );
    assert_checkpoint(&source, &config, &original);
}

#[test]
fn imports_saved_browser_results_without_fetching_the_listing() {
    let (_temp, mut config, source) = setup();
    config.max_pages = 1;
    let next = source.page(4).unwrap();
    let original = png(64, 48, [1, 2, 3]);
    let html = listing(&[ORIGINAL], Some(next.as_str())).into_bytes();
    let mut transport = SavedListing::new(
        html.clone(),
        MockTransport::new([media(ORIGINAL, &original)]),
    );
    let report = run(&source, &config, None, &mut transport).unwrap();
    transport.media.assert_done();
    assert_eq!((report.pages, report.saved), (1, 1));
    assert_eq!(report.stop, Stop::SavedPage);
    assert_eq!(report.next_page, Some(next.clone()));

    let mut transport = SavedListing::new(html, MockTransport::new([]));
    let mut events = Vec::new();
    let report = run_with(
        &source,
        &config,
        None,
        &mut transport,
        &mut OnEvent(|event| events.push(event)),
    )
    .unwrap();
    transport.media.assert_done();
    assert_eq!(report.next_page, Some(next));
    assert_eq!(
        events,
        [
            Progress::ReadingSavedPage,
            Progress::PageProcessed {
                page: 1,
                originals: 1,
                already_archived: 1,
                attempted: 0,
            },
        ]
    );
}

#[test]
fn prompted_retry_continues_at_the_blocked_page_on_the_same_transport() {
    let (_temp, config, source) = setup();
    let first = png(32, 24, [1, 2, 3]);
    let second = png(32, 24, [4, 5, 6]);
    let verification = source.url.join("/showcaptcha?state=test").unwrap();
    let mut blocked = page(&source, 1, &[], None);
    blocked.response.url = verification.clone();
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &first),
        blocked,
        page(&source, 1, &[SECOND], None),
        media(SECOND, &second),
        page(&source, 2, &[], None),
    ]);
    let mut prompts = 0;
    let report = run_with(
        &source,
        &config,
        None,
        &mut transport,
        &mut OnChallenge(|challenge: &Challenge| {
            prompts += 1;
            assert_eq!(challenge.url, verification);
            assert!(challenge.can_import_results);
            assert_eq!(indexed_entries(&config).len(), 1);
            true
        }),
    )
    .unwrap();
    transport.assert_done();
    assert_eq!(prompts, 1);
    assert_eq!((report.pages, report.saved, report.attempted), (3, 2, 2));
}

#[test]
fn repeated_challenges_cannot_trigger_unlimited_manual_retries() {
    let (_temp, config, source) = setup();
    let requests: [_; MAX_CHALLENGE_RETRIES + 1] = std::array::from_fn(|_| {
        let mut blocked = page(&source, 0, &[], None);
        blocked.response.url = source.url.join("/showcaptcha").unwrap();
        blocked
    });
    let mut transport = MockTransport::new(requests);
    let mut prompts = 0;
    let result = run_with(
        &source,
        &config,
        None,
        &mut transport,
        &mut OnChallenge(|_: &Challenge| {
            prompts += 1;
            true
        }),
    );
    assert!(result.unwrap_err().is::<Challenge>());
    assert_eq!(prompts, MAX_CHALLENGE_RETRIES);
    transport.assert_done();
}

#[test]
fn archives_and_links_similar_results_under_the_seed_without_duplicate_files() {
    let (temp, mut config, source) = setup();
    assert_eq!(Config::default().max_pages, 2);
    config.max_pages = 1;
    let images = [
        png(64, 48, [1, 2, 3]),
        png(64, 48, [4, 5, 6]),
        png(64, 48, [7, 8, 9]),
    ];
    let mut first = MockTransport::new([
        page(&source, 0, &[ORIGINAL, SECOND], None),
        media(ORIGINAL, &images[0]),
        media(SECOND, &images[1]),
    ]);
    run(&source, &config, None, &mut first).unwrap();
    first.assert_done();
    let entries = indexed_entries(&config);
    let seed = entries[0]["sha256"].as_str().unwrap();
    let known = entries[1]["sha256"].as_str().unwrap();
    let original = Archive::seed(&config.output, seed).unwrap().original;
    let similar = Source::similar_for(&original, &config.domain).unwrap();
    assert_eq!(
        similar
            .url
            .query_pairs()
            .find(|(key, _)| key == "url")
            .unwrap()
            .1,
        ORIGINAL
    );
    let mut second = MockTransport::new([
        page(&similar, 0, &[ORIGINAL, SECOND, MIRROR, THIRD], None),
        media(MIRROR, &images[1]),
        media(THIRD, &images[2]),
    ]);
    let report = archive_source(&similar, Some(seed), &config, &mut second, &mut ()).unwrap();
    second.assert_done();
    assert_eq!((report.saved, report.duplicates), (1, 2));
    assert_eq!(image_files(&config).len(), 3);
    let file = temp.path().join("similar.html");
    fs::write(&file, listing(&[THIRD, MIRROR], None)).unwrap();
    let report =
        archive_saved_page(similar.url.as_str(), file, Some(seed), &config, &mut ()).unwrap();
    assert_eq!((report.saved, report.duplicates), (0, 2));

    let path = config.output.join("index.json");
    let index: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let new = index["entries"][2]["sha256"].as_str().unwrap();
    assert_eq!(index["similar"][seed], json!([known, new]));
    let html = fs::read_to_string(config.output.join("index.html")).unwrap();
    let data = crate::gallery::embedded_data(&html);
    let seed_item = data["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == seed)
        .unwrap();
    assert_eq!(
        seed_item["command"],
        format!(
            "yandex --similar-to {seed} --output . --offline --progress --max-pages 2 --limit 100"
        )
    );
    assert_eq!(data["similar"], json!({ seed: [known, new] }));
}

#[test]
fn saved_page_limit_does_not_suggest_skipping_unprocessed_originals() {
    let (_temp, mut config, source) = setup();
    config.max_pages = 1;
    config.limit = 1;
    let next = source.page(4).unwrap();
    let original = png(64, 48, [1, 2, 3]);
    let mut transport = SavedListing::new(
        listing(&[ORIGINAL, SECOND], Some(next.as_str())).into_bytes(),
        MockTransport::new([media(ORIGINAL, &original)]),
    );
    let report = run(&source, &config, None, &mut transport).unwrap();
    transport.media.assert_done();
    assert_eq!(report.stop, Stop::Limit);
    assert_eq!(report.next_page, None);
}

#[test]
fn inline_challenge_reports_the_page_that_hosts_it() {
    let (_temp, config, source) = setup();
    let url = source.page(0).unwrap();
    let mut transport = MockTransport::new([Exchange::ok(
        url.clone(),
        true,
        "<form action='/checkcaptcha'></form>",
    )]);
    let error = run(&source, &config, None, &mut transport).unwrap_err();
    transport.assert_done();
    assert_eq!(error.downcast_ref::<Challenge>().unwrap().url, url);
}

#[test]
fn accepts_an_ordinary_redirect_already_resolved_by_transport() {
    let (_temp, config, source) = setup();
    let original = png(64, 48, [1, 2, 3]);
    let relative_next = "?text=macro+garden&p=7";
    let mut redirected = Exchange::ok(
        source.page(0).unwrap(),
        true,
        listing(&[ORIGINAL], Some(relative_next)),
    );
    redirected
        .response
        .url
        .set_host(Some("www.yandex.by"))
        .unwrap();
    let final_next = redirected.response.url.join(relative_next).unwrap();
    let mut transport = MockTransport::new([
        redirected,
        media(ORIGINAL, &original),
        Exchange::ok(final_next, true, listing(&[], None)),
    ]);

    let report = run(&source, &config, None, &mut transport).unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::Exhausted);
    assert_eq!((report.pages, report.saved), (2, 1));
    assert!(report.warnings.is_empty());
}

#[test]
fn original_rate_limit_stops_immediately_and_checkpoints_completed_work() {
    let (_temp, config, source) = setup();
    let original = png(64, 48, [1, 2, 3]);
    let mut throttled = media(SECOND, b"");
    throttled.response.status = StatusCode::TOO_MANY_REQUESTS;
    throttled.response.retry_after = Some("30".into());
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL, SECOND, MIRROR], None),
        media(ORIGINAL, &original),
        throttled,
    ]);

    let error = run(&source, &config, None, &mut transport).unwrap_err();

    transport.assert_done();
    assert_rate_limit(error);
    assert_checkpoint(&source, &config, &original);
}

#[test]
fn listing_rate_limit_stops_pagination_and_checkpoints_completed_work() {
    let (_temp, config, source) = setup();
    let original = png(64, 48, [1, 2, 3]);
    let mut throttled = page(&source, 1, &[], None);
    throttled.response.status = StatusCode::TOO_MANY_REQUESTS;
    throttled.response.retry_after = Some("30".into());
    throttled.response.body.clear();
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &original),
        throttled,
    ]);

    let error = run(&source, &config, None, &mut transport).unwrap_err();

    transport.assert_done();
    assert_rate_limit(error);
    assert_checkpoint(&source, &config, &original);
}

fn assert_rate_limit(error: anyhow::Error) {
    let message = error.to_string();
    assert!(message.contains("HTTP 429"), "{message}");
    assert!(message.contains("Retry-After: 30"), "{message}");
}

fn assert_checkpoint(source: &Source, config: &Config, original: &[u8]) {
    let files = image_files(config);
    assert_eq!(files.len(), 1);
    assert_eq!(fs::read(&files[0]).unwrap(), original);
    let entries = indexed_entries(config);
    assert_eq!(entries.len(), 1);
    let offline = fs::read_to_string(config.output.join("index.html")).unwrap();
    let path = entries[0]["path"].as_str().unwrap();
    let data = crate::gallery::embedded_data(&offline);
    assert_eq!(data["items"][0]["path"], path);
    let mut rerun = MockTransport::new([
        page(source, 0, &[ORIGINAL], None),
        page(source, 1, &[], None),
    ]);

    let report = run(source, config, None, &mut rerun).unwrap();

    rerun.assert_done();
    assert_eq!(
        (report.attempted, report.saved, report.duplicates),
        (0, 0, 1)
    );
    assert_eq!(image_files(config), files);
}

#[test]
fn interruption_stops_before_the_next_download_and_finalizes_the_gallery() {
    let (_temp, config, source) = setup();
    let original = png(64, 48, [1, 2, 3]);
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL, SECOND, MIRROR], None),
        media(ORIGINAL, &original),
    ]);
    let interrupt = config.interrupt.clone();

    let report = run_with(
        &source,
        &config,
        None,
        &mut transport,
        &mut OnEvent(|event| {
            if matches!(event, Progress::OriginalDone { .. }) {
                interrupt.trigger();
            }
        }),
    )
    .unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::Interrupted);
    assert_eq!((report.attempted, report.saved), (1, 1));
    let html = fs::read_to_string(config.output.join("index.html")).unwrap();
    let data = crate::gallery::embedded_data(&html);
    assert_eq!(data["live"], false);
    assert_eq!(data["items"].as_array().unwrap().len(), 1);
}

fn seeded_archive() -> (TempDir, Config, String) {
    let (temp, config, source) = setup();
    let original = png(64, 48, [9, 8, 7]);
    let mut transport = MockTransport::new([
        page(&source, 0, &[ORIGINAL], None),
        media(ORIGINAL, &original),
        page(&source, 1, &[], None),
    ]);
    run(&source, &config, None, &mut transport).unwrap();
    let seed = indexed_entries(&config)[0]["sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    (temp, config, seed)
}

fn similar_run(
    config: &Config,
    seed: &str,
    transport: &mut impl Transport,
    events: &mut Vec<Progress>,
) -> Result<Report> {
    let image = Archive::seed(&config.output, seed).unwrap();
    search_similar(
        &image,
        config,
        transport,
        &mut OnEvent(|event| events.push(event)),
    )
}

#[test]
fn similar_images_come_from_the_viewer_when_it_has_related_results() {
    let (_temp, config, seed) = seeded_archive();
    let image = Archive::seed(&config.output, &seed).unwrap();
    assert_eq!(image.text.as_deref(), Some("macro garden"));
    let viewer = Source::viewer_for(&image.original, "macro garden", &config.domain).unwrap();
    let html = format!(
        r#"<div data-state='{{"initialState":{{"viewer":{{}},"related":{{"data":[{{"origUrl":"{SECOND}"}}]}}}}}}'></div>"#
    );
    let mut transport = MockTransport::new([
        Exchange::ok(viewer.url.clone(), true, html),
        media(SECOND, &png(32, 32, [1, 1, 1])),
    ]);
    let mut events = Vec::new();

    let report = similar_run(&config, &seed, &mut transport, &mut events).unwrap();

    transport.assert_done();
    assert_eq!(report.saved, 1);
    assert!(!events.contains(&Progress::UsingReverseSearch));
    let index = indexed_index(&config);
    assert_eq!(index["similar"][&seed].as_array().unwrap().len(), 1);
}

#[test]
fn similar_images_fall_back_to_reverse_search_when_the_viewer_has_none() {
    let (_temp, config, seed) = seeded_archive();
    let image = Archive::seed(&config.output, &seed).unwrap();
    let viewer = Source::viewer_for(&image.original, "macro garden", &config.domain).unwrap();
    let reverse = Source::similar_for(&image.original, &config.domain).unwrap();
    let mut transport = MockTransport::new([
        Exchange::ok(viewer.url.clone(), true, "<html><body></body></html>"),
        page(&reverse, 0, &[THIRD], None),
        media(THIRD, &png(30, 20, [2, 2, 2])),
        page(&reverse, 1, &[], None),
    ]);
    let mut events = Vec::new();

    let report = similar_run(&config, &seed, &mut transport, &mut events).unwrap();

    transport.assert_done();
    assert_eq!(report.saved, 1);
    assert!(events.contains(&Progress::UsingReverseSearch));
    let index = indexed_index(&config);
    assert_eq!(index["similar"][&seed].as_array().unwrap().len(), 1);
}

#[test]
fn a_viewer_challenge_stops_without_falling_back() {
    let (_temp, config, seed) = seeded_archive();
    let image = Archive::seed(&config.output, &seed).unwrap();
    let viewer = Source::viewer_for(&image.original, "macro garden", &config.domain).unwrap();
    let mut transport = MockTransport::new([Exchange::ok(
        viewer.url.clone(),
        true,
        "<form action='/checkcaptcha'></form>",
    )]);
    let mut events = Vec::new();

    let error = similar_run(&config, &seed, &mut transport, &mut events).unwrap_err();

    transport.assert_done();
    assert!(error.is::<Challenge>());
    assert!(!events.contains(&Progress::UsingReverseSearch));
}

#[test]
fn a_stop_during_the_viewer_does_not_start_reverse_search() {
    let (_temp, config, seed) = seeded_archive();
    let image = Archive::seed(&config.output, &seed).unwrap();
    let viewer = Source::viewer_for(&image.original, "macro garden", &config.domain).unwrap();
    // The viewer has no related images, which would normally fall back.
    let mut transport = MockTransport::new([Exchange::ok(
        viewer.url.clone(),
        true,
        "<html><body></body></html>",
    )]);
    let interrupt = config.interrupt.clone();

    let report = search_similar(
        &image,
        &config,
        &mut transport,
        &mut OnEvent(|event| {
            assert_ne!(event, Progress::UsingReverseSearch);
            if matches!(event, Progress::FetchingPage { .. }) {
                interrupt.trigger();
            }
        }),
    )
    .unwrap();

    transport.assert_done();
    assert_eq!(report.stop, Stop::Interrupted);
}

fn indexed_index(config: &Config) -> Value {
    serde_json::from_slice(&fs::read(config.output.join("index.json")).unwrap()).unwrap()
}

#[test]
fn an_uploaded_picture_is_searched_by_uploading_its_file() {
    let (_temp, config, _source) = setup();
    let picture = png(40, 30, [5, 6, 7]);
    let id = Archive::import_image(&config.output, &picture, "fox.png", true).unwrap();
    let upload = Source::upload_url(&config.domain).unwrap();
    // Yandex answers from a regional host; results come from that host.
    let mut answered = Exchange::ok(
        upload.clone(),
        true,
        r#"{"blocks":[{"params":{"cbirId":"1/AbC","originalImageUrl":"https://avatars.mds.yandex.net/get-images-cbir/1/AbC/orig"}}]}"#,
    );
    answered.response.url =
        Url::parse("https://yandex.kz/images/search?rpt=imageview&format=json").unwrap();
    let results = Source::uploaded(
        &answered.response.url,
        std::str::from_utf8(&answered.response.body).unwrap(),
    )
    .unwrap();
    let mut transport = MockTransport::new([
        answered,
        page(&results, 0, &[SECOND], None),
        media(SECOND, &png(33, 22, [1, 2, 3])),
        page(&results, 1, &[], None),
    ]);
    let mut events = Vec::new();

    let report = similar_run(&config, &id, &mut transport, &mut events).unwrap();

    transport.assert_done();
    assert_eq!(report.saved, 1);
    assert!(events.contains(&Progress::UploadingImage));
    assert!(!events.contains(&Progress::UsingReverseSearch));
    assert_eq!(
        indexed_index(&config)["similar"][&id]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn a_captcha_on_upload_can_be_solved_and_the_upload_repeated() {
    let (_temp, config, _source) = setup();
    let picture = png(40, 30, [5, 6, 7]);
    let id = Archive::import_image(&config.output, &picture, "fox.png", true).unwrap();
    let upload = Source::upload_url(&config.domain).unwrap();
    let blocked = || {
        let mut blocked = Exchange::ok(upload.clone(), true, "");
        blocked.response.url = upload.join("/showcaptcha?state=upload").unwrap();
        blocked
    };
    let mut transport = MockTransport::new([blocked(), blocked()]);
    let image = Archive::seed(&config.output, &id).unwrap();
    let mut asked = Vec::new();
    let error = search_similar(
        &image,
        &config,
        &mut transport,
        &mut OnChallenge(|challenge: &Challenge| {
            asked.push(challenge.url.clone());
            asked.len() == 1
        }),
    )
    .unwrap_err();
    transport.assert_done();
    assert_eq!(
        asked.len(),
        2,
        "the upload was repeated after the first CAPTCHA"
    );
    assert!(
        !error
            .downcast_ref::<Challenge>()
            .unwrap()
            .can_import_results
    );
}

#[test]
fn importing_a_picture_file_is_repeatable_and_needs_a_file() {
    let (temp, config, _source) = setup();
    let path = temp.path().join("fox.png");
    fs::write(&path, png(12, 8, [4, 5, 6])).unwrap();

    let id = crate::import_picture(&path, &config).unwrap();

    assert_eq!(crate::import_picture(&path, &config).unwrap(), id);
    assert_eq!(indexed_entries(&config).len(), 1);
    assert!(Archive::seed(&config.output, &id).is_ok());
    assert!(crate::import_picture(temp.path(), &config).is_err());
}
