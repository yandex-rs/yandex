//! Public archive operations and the collection pipeline.

mod pipeline;

use std::{fs::File, io::Read, path::Path};

use anyhow::{Context, Result};
use serde::Serialize;
use url::Url;

use self::pipeline::run;
use crate::{
    Config,
    discovery::{Mode, Source},
    evaluation::{Evaluation, Evaluator},
    storage::Archive,
    transport::{Http, MAX_PAGE_BYTES, SavedListing, Transport},
};

type Evaluate<'a> = dyn Fn(&[u8], &str) -> Result<Evaluation> + 'a;

/// The normal stopping condition of an archive run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Stop {
    Limit,
    PageLimit,
    SavedPage,
    Exhausted,
    RepeatedPage,
    /// [`Config::interrupt`] was triggered; completed work was kept.
    Interrupted,
}

/// Counts for this invocation. Previous entries are not counted again.
#[derive(Debug, Serialize)]
pub struct Report {
    pub stop: Stop,
    pub pages: usize,
    pub attempted: usize,
    pub saved: usize,
    pub review: usize,
    pub discarded: usize,
    pub duplicates: usize,
    pub unavailable: usize,
    pub evaluation_failures: usize,
    /// A bounded sample; `unavailable` and `evaluation_failures` count all failures.
    pub warnings: Vec<String>,
    /// The browser's next results link, if a complete saved page exposed one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_page: Option<Url>,
}

impl Report {
    fn new() -> Self {
        Self {
            stop: Stop::PageLimit,
            pages: 0,
            attempted: 0,
            saved: 0,
            review: 0,
            discarded: 0,
            duplicates: 0,
            unavailable: 0,
            evaluation_failures: 0,
            warnings: Vec::new(),
            next_page: None,
        }
    }

    fn count(&mut self, outcome: Outcome) {
        *match outcome {
            Outcome::Saved => &mut self.saved,
            Outcome::Review => &mut self.review,
            Outcome::Discarded => &mut self.discarded,
            Outcome::Duplicate => &mut self.duplicates,
            Outcome::Unavailable => &mut self.unavailable,
        } += 1;
    }

    fn warn(&mut self, text: String) {
        if self.warnings.len() < 10 {
            self.warnings.push(text);
        }
    }
}

/// A progress update for reading a results page or processing its originals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Progress {
    ReadingSavedPage,
    FetchingPage {
        page: usize,
        max_pages: usize,
    },
    FetchingOriginal {
        attempt: usize,
        limit: usize,
        saved: usize,
        review: usize,
        unavailable: usize,
    },
    PageProcessed {
        page: usize,
        originals: usize,
        already_archived: usize,
        attempted: usize,
    },
    /// An attempted original finished with this outcome.
    OriginalDone {
        attempt: usize,
        limit: usize,
        outcome: Outcome,
    },
}

/// What happened to one attempted original.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// Retained under `images/`.
    Saved,
    /// Retained under `review/`.
    Review,
    /// Recorded without keeping the bytes.
    Discarded,
    /// Identical bytes were already archived under another URL.
    Duplicate,
    /// The download failed or the bytes were not a supported image.
    Unavailable,
}

/// Yandex returned a challenge. Existing archive files and the index are preserved.
#[derive(Debug)]
pub struct Challenge {
    /// The final Yandex challenge URL, or the Yandex page hosting an inline challenge.
    /// It may contain temporary verification state; do not share or publish it.
    pub url: Url,
    /// Whether a browser-saved results page can replace the blocked listing.
    pub can_import_results: bool,
}

impl std::fmt::Display for Challenge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Yandex requires verification. Completed work was preserved.\n\
             Open this link in your browser to complete the CAPTCHA:\n  {}\n\
             Browser verification may not carry over to this HTTP client.",
            self.url
        )
    }
}

impl std::error::Error for Challenge {}

/// Rebuild an existing archive's HTML gallery from its JSON index without network access.
pub fn generate_offline(dir: impl AsRef<Path>) -> Result<()> {
    Archive::generate_offline(dir.as_ref())
}

/// Discover and archive originals. This uses blocking HTTP; run it off async executor threads.
///
/// For an interactive challenge or HTTP 429 the run stops, but completed entries are
/// checkpointed. Rerunning into the same output directory skips known URLs and content.
pub fn archive(input: &str, config: &Config) -> Result<Report> {
    archive_with_progress(input, config, |_| {})
}

/// Like [`archive`], but reports progress synchronously. HTTP redirects
/// do not emit extra events.
pub fn archive_with_progress(
    input: &str,
    config: &Config,
    progress: impl FnMut(Progress),
) -> Result<Report> {
    archive_with_challenge_retry(input, config, progress, |_| false)
}

/// Archive with an optional manual retry at a challenge. Return `true` from
/// `retry` to repeat the blocked request with the same HTTP client, or `false`
/// to stop. There are at most three user-directed retries per request.
/// This does not read browser cookies or automate verification.
pub fn archive_with_challenge_retry(
    input: &str,
    config: &Config,
    mut progress: impl FnMut(Progress),
    mut retry: impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    config.validate()?;
    let source = Source::parse(input, &config.domain, &config.search.query())?;
    archive_source(
        &source,
        config,
        &mut Http::new(config)?,
        &mut progress,
        &mut retry,
    )
}

/// Archive Yandex similar results into an existing archive and associate them
/// with the locally retained image identified by its SHA-256 ID. Pass a dedicated
/// similar-results URL to override the reverse search built from the original URL.
pub fn archive_similar(
    image_id: &str,
    results_url: Option<&str>,
    config: &Config,
    mut progress: impl FnMut(Progress),
    mut retry: impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    config.validate()?;
    let original = Archive::seed_original(&config.output, image_id)?;
    let mut source = if let Some(url) = results_url {
        let source = Source::parse(url, &config.domain, &Default::default())?;
        anyhow::ensure!(
            source.mode == Mode::Similar,
            "expected a dedicated Yandex similar-results URL"
        );
        source
    } else {
        Source::similar_for(&original, &config.domain)?
    };
    source.archive_seed = Some(image_id.to_owned());
    archive_source(
        &source,
        config,
        &mut Http::new(config)?,
        &mut progress,
        &mut retry,
    )
}

/// Import a results page saved in a browser after manual verification.
///
/// `results_url` is the exact browser address of the results (not the CAPTCHA
/// URL). This reads one local HTML document and fetches its originals without
/// requesting the Yandex listing or sharing browser cookies. Text and
/// dedicated similar-results pages are supported; a viewer's lazy-loaded feed
/// is not part of the saved HTML.
pub fn archive_saved_page(
    results_url: &str,
    html_path: impl AsRef<Path>,
    config: &Config,
    progress: impl FnMut(Progress),
) -> Result<Report> {
    archive_saved_page_for(results_url, html_path.as_ref(), config, None, progress)
}

/// Import browser-saved similar results and associate them with an archived image.
pub fn archive_saved_similar_page(
    image_id: &str,
    results_url: &str,
    html_path: impl AsRef<Path>,
    config: &Config,
    progress: impl FnMut(Progress),
) -> Result<Report> {
    Archive::seed_original(&config.output, image_id)?;
    archive_saved_page_for(
        results_url,
        html_path.as_ref(),
        config,
        Some(image_id),
        progress,
    )
}

fn archive_saved_page_for(
    results_url: &str,
    path: &Path,
    config: &Config,
    image_id: Option<&str>,
    mut progress: impl FnMut(Progress),
) -> Result<Report> {
    config.validate()?;
    let url = Url::parse(results_url).context("--from-html requires the URL of the saved page")?;
    let mut source = Source::parse(url.as_str(), &config.domain, &Default::default())?;
    anyhow::ensure!(
        source.mode != Mode::Viewer,
        "save a search or dedicated similar-results page, not an image viewer"
    );
    if let Some(image_id) = image_id {
        anyhow::ensure!(
            source.mode == Mode::Similar,
            "save the dedicated Yandex similar-results page for this seed"
        );
        source.archive_seed = Some(image_id.to_owned());
    }
    let metadata = path
        .metadata()
        .with_context(|| format!("inspect saved results {}", path.display()))?;
    anyhow::ensure!(metadata.is_file(), "saved results must be a regular file");
    anyhow::ensure!(
        metadata.len() <= MAX_PAGE_BYTES as u64,
        "saved results exceed 16 MiB"
    );
    let file =
        File::open(path).with_context(|| format!("open saved results {}", path.display()))?;
    let mut html = Vec::new();
    file.take(MAX_PAGE_BYTES as u64 + 1)
        .read_to_end(&mut html)?;
    anyhow::ensure!(html.len() <= MAX_PAGE_BYTES, "saved results exceed 16 MiB");
    let mut transport = SavedListing {
        html: Some(html),
        media: Http::new(config)?,
    };
    let single_page = Config {
        max_pages: 1,
        ..config.clone()
    };
    archive_source(
        &source,
        &single_page,
        &mut transport,
        &mut progress,
        &mut |_| false,
    )
    .context(
        "import saved results (make sure you saved the results after verification, not the CAPTCHA)",
    )
}

fn archive_source(
    source: &Source,
    config: &Config,
    transport: &mut impl Transport,
    progress: &mut impl FnMut(Progress),
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    let goal = source
        .url
        .query_pairs()
        .find_map(|(key, value)| (key == "text").then(|| value.into_owned()))
        .unwrap_or_default();
    let evaluator = config
        .evaluation
        .clone()
        .map(|cfg| Evaluator::new(cfg, &goal))
        .transpose()?;
    let evaluate = evaluator
        .as_ref()
        .map(|evaluator| move |bytes: &[u8], mime: &str| evaluator.evaluate(bytes, mime));
    run(
        source,
        config,
        evaluate.as_ref().map(|eval| eval as &Evaluate<'_>),
        transport,
        progress,
        retry,
    )
}

#[cfg(test)]
mod tests;
