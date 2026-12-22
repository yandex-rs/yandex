//! Similar images for an archived image: the image viewer's related images,
//! reverse image search by URL, or reverse image search by uploading the file.

use std::{fs, path::Path};

use anyhow::{Context, Result, ensure};

use super::{Report, Stop, archive_source};
use crate::{
    Config, Observer, Progress,
    discovery::{Mode, NoRelatedFeed, Source, is_http},
    storage::{Archive, Format, Seed, search_copy},
    transport::{Http, Request, Transport, fetch},
};

/// Archive images similar to a locally retained image, identified by its
/// SHA-256 ID, and link them to it.
///
/// Without `results_url`, this first opens the image the way Yandex does when
/// the result is clicked in a text search (`img_url=…&rpt=simage`), and follows
/// that viewer's related-images feed. If the image has no search text, or the
/// viewer offers no related images, it falls back to reverse image search
/// (`/search?url=…`) with the remaining limits. An image without a public URL
/// (an upload) is searched by uploading its local file. A verification
/// challenge or rate limit stops the run instead of falling back. Pass a
/// viewer or dedicated similar-results URL to use that page only.
pub fn archive_similar(
    image_id: &str,
    results_url: Option<&str>,
    config: &Config,
    observer: &mut impl Observer,
) -> Result<Report> {
    config.validate()?;
    let seed = Archive::seed(&config.output, image_id)?;
    let mut http = Http::new(config)?;
    let Some(url) = results_url else {
        return search_similar(&seed, config, &mut http, observer);
    };
    let source = Source::parse(url, &config.domain, &config.search)?;
    ensure!(
        matches!(source.mode, Mode::Similar | Mode::Viewer),
        "expected a Yandex image viewer or similar-results URL"
    );
    archive_source(&source, Some(&seed.id), config, &mut http, observer)
}

/// Store a local picture in the archive at `config.output` (created if
/// needed) and return its image ID, for [`archive_similar`] or
/// [`archive_saved_page`](crate::archive_saved_page). The same bytes are
/// stored only once, so repeating this returns the same ID.
pub fn import_picture(path: impl AsRef<Path>, config: &Config) -> Result<String> {
    config.validate()?;
    let path = path.as_ref();
    let metadata = fs::metadata(path).with_context(|| format!("open {}", path.display()))?;
    ensure!(metadata.is_file(), "{} is not a file", path.display());
    ensure!(
        metadata.len() <= config.max_image_bytes() as u64,
        "the image is larger than max_image_mib"
    );
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let name = path
        .file_name()
        .map_or_else(|| "image".into(), |name| name.to_string_lossy());
    Archive::import_image(&config.output, &bytes, &name, config.offline)
}

/// Search with the viewer's related images, then with reverse image search. A
/// seed without a public URL is searched by uploading its file.
pub(super) fn search_similar(
    seed: &Seed,
    config: &Config,
    transport: &mut impl Transport,
    observer: &mut impl Observer,
) -> Result<Report> {
    let public = is_http(&seed.original);
    let mut report = Report::new();
    let mut viewer_pages = 0;
    if let Some(text) = seed.text.as_ref().filter(|_| public) {
        let viewer = Source::viewer_for(&seed.original, text, &config.domain)?;
        match archive_source(&viewer, Some(&seed.id), config, transport, observer) {
            // Anything found, including results already in the archive, counts.
            Ok(found) if found.attempted + found.duplicates > 0 => return Ok(found),
            Ok(empty) => {
                viewer_pages = empty.pages;
                report = empty;
            }
            Err(error) if error.is::<NoRelatedFeed>() => viewer_pages = 1,
            Err(error) => return Err(error),
        }
    }
    // A stop requested during the viewer ends the run; no second search starts.
    if config.interrupt.is_triggered() {
        report.stop = Stop::Interrupted;
        return Ok(report);
    }
    if !public {
        return search_by_upload(seed, config, transport, observer);
    }
    observer.progress(Progress::UsingReverseSearch);
    // The viewer's page loads count toward the limit, but the fallback always
    // gets at least one page.
    let remaining = Config {
        max_pages: config.max_pages.saturating_sub(viewer_pages).max(1),
        ..config.clone()
    };
    let reverse = Source::similar_for(&seed.original, &config.domain)?;
    report.absorb(archive_source(
        &reverse,
        Some(&seed.id),
        &remaining,
        transport,
        observer,
    )?);
    Ok(report)
}

/// Upload the archived file, as the site's "search by image" form does, and
/// archive the similar results Yandex returns for it.
fn search_by_upload(
    seed: &Seed,
    config: &Config,
    transport: &mut impl Transport,
    observer: &mut impl Observer,
) -> Result<Report> {
    let original = fs::read(&seed.file).context("read the image to upload")?;
    // Large pictures are sent as a smaller JPEG copy; the archive keeps the original.
    let (image, format) = match search_copy(&original).context("prepare the image to upload")? {
        Some(copy) => (copy, Format::Jpeg),
        None => (original, seed.format),
    };
    observer.progress(Progress::UploadingImage);
    let request = Request::Upload {
        url: &Source::upload_url(&config.domain)?,
        image: &image,
        format,
    };
    let response = fetch(transport, &request, false, observer)?;
    response.check()?;
    let source = Source::uploaded(&response.url, &response.text())?;
    archive_source(&source, Some(&seed.id), config, transport, observer)
}
