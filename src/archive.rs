//! Public archive operations.

mod pipeline;
mod report;
mod similar;

use std::{fs::File, io::Read, path::Path};

use anyhow::{Context, Result, ensure};

use self::pipeline::Run;
pub use self::{
    report::{Report, Stop},
    similar::{archive_similar, import_picture},
};
use crate::{
    Config, Observer,
    discovery::{Mode, Source, search_text},
    evaluation::Evaluator,
    storage::Archive,
    transport::{Http, MAX_PAGE_BYTES, SavedListing, Transport},
};

/// Rebuild an existing archive's HTML gallery from its JSON index without network access.
pub fn generate_offline(dir: impl AsRef<Path>) -> Result<()> {
    Archive::generate_offline(dir.as_ref())
}

/// Discover and archive originals for a text query or a Yandex Images URL.
/// This uses blocking HTTP; run it off async executor threads.
///
/// At a [`Challenge`](crate::Challenge) that `observer` does not retry, or at
/// HTTP 429, the run stops, but completed entries are checkpointed. Rerunning
/// into the same output directory skips known URLs and content.
pub fn archive(input: &str, config: &Config, observer: &mut impl Observer) -> Result<Report> {
    config.validate()?;
    let source = Source::parse(input, &config.domain, &config.search)?;
    archive_source(&source, None, config, &mut Http::new(config)?, observer)
}

/// Import a results page saved in a browser after manual verification.
///
/// `results_url` is the exact browser address of the results (not the CAPTCHA
/// URL). This reads one local HTML document and fetches its originals without
/// requesting the Yandex listing or sharing browser cookies. Text and
/// dedicated similar-results pages are supported; a viewer's lazy-loaded feed
/// is not part of the saved HTML.
///
/// With `similar_to`, the ID of an archived image, the page must be a
/// similar-results page, and its images are linked to that image.
pub fn archive_saved_page(
    results_url: &str,
    html_path: impl AsRef<Path>,
    similar_to: Option<&str>,
    config: &Config,
    observer: &mut impl Observer,
) -> Result<Report> {
    config.validate()?;
    let source = Source::from_url(results_url.trim())
        .context("a saved page needs the browser's URL of the results")?;
    ensure!(
        source.mode != Mode::Viewer,
        "save a search or dedicated similar-results page, not an image viewer"
    );
    if let Some(image_id) = similar_to {
        // Fail on an unknown image before reading the page.
        Archive::seed(&config.output, image_id)?;
        ensure!(
            source.mode == Mode::Similar,
            "save the dedicated Yandex similar-results page for this seed"
        );
    }
    let mut transport = SavedListing::new(read_saved_page(html_path.as_ref())?, Http::new(config)?);
    let single_page = Config {
        max_pages: 1,
        ..config.clone()
    };
    archive_source(&source, similar_to, &single_page, &mut transport, observer).context(
        "import saved results (make sure you saved the results after verification, not the CAPTCHA)",
    )
}

fn read_saved_page(path: &Path) -> Result<Vec<u8>> {
    let metadata = path
        .metadata()
        .with_context(|| format!("inspect saved results {}", path.display()))?;
    ensure!(metadata.is_file(), "saved results must be a regular file");
    let file =
        File::open(path).with_context(|| format!("open saved results {}", path.display()))?;
    let mut html = Vec::new();
    file.take(MAX_PAGE_BYTES as u64 + 1)
        .read_to_end(&mut html)?;
    ensure!(html.len() <= MAX_PAGE_BYTES, "saved results exceed 16 MiB");
    Ok(html)
}

/// Archive the results of `source`, linked to the archived image `seed` if given.
fn archive_source(
    source: &Source,
    seed: Option<&str>,
    config: &Config,
    transport: &mut impl Transport,
    observer: &mut impl Observer,
) -> Result<Report> {
    let evaluator = config
        .evaluation
        .clone()
        .map(|evaluation| Evaluator::new(evaluation, &search_text(&source.url).unwrap_or_default()))
        .transpose()?;
    let evaluate = evaluator
        .as_ref()
        .map(|evaluator| |bytes: &[u8], mime: &str| evaluator.evaluate(bytes, mime));
    Run {
        source,
        seed,
        config,
        evaluate: evaluate.as_ref().map(|evaluate| evaluate as _),
    }
    .execute(transport, observer)
}

#[cfg(test)]
mod tests;
