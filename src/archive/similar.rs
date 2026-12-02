//! Similar images for an archived image: the image viewer's related images,
//! reverse image search by URL, or reverse image search by uploading the file.

use std::{fs, path::Path};

use anyhow::{Context, Result};

use super::{Challenge, Progress, Report, Stop, archive_source};
use crate::{
    Config,
    discovery::{Mode, NoRelatedFeed, Source, is_challenge, is_http},
    storage::{Archive, Seed, search_copy},
    transport::{Http, MAX_CHALLENGE_RETRIES, Transport},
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
    mut progress: impl FnMut(Progress),
    mut retry: impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    config.validate()?;
    let seed = Archive::seed(&config.output, image_id)?;
    let mut http = Http::new(config)?;
    if let Some(url) = results_url {
        let mut source = Source::parse(url, &config.domain, &Default::default())?;
        anyhow::ensure!(
            matches!(source.mode, Mode::Similar | Mode::Viewer),
            "expected a Yandex image viewer or similar-results URL"
        );
        source.archive_seed = Some(image_id.to_owned());
        return archive_source(&source, config, &mut http, &mut progress, &mut retry);
    }
    similar_with_fallback(
        image_id,
        &seed,
        config,
        &mut http,
        &mut progress,
        &mut retry,
    )
}

pub(super) fn similar_with_fallback(
    image_id: &str,
    seed: &Seed,
    config: &Config,
    transport: &mut impl Transport,
    progress: &mut impl FnMut(Progress),
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    let mut viewer_pages = 0;
    let mut first = None;
    if let Some(text) = seed.text.as_ref().filter(|_| is_http(&seed.original)) {
        let mut viewer = Source::viewer_for(&seed.original, text, &config.domain)?;
        viewer.archive_seed = Some(image_id.to_owned());
        match archive_source(&viewer, config, transport, progress, retry) {
            // Anything found, including results already in the archive, counts.
            Ok(report) if report.attempted + report.duplicates > 0 => return Ok(report),
            Ok(report) => {
                viewer_pages = report.pages;
                first = Some(report);
            }
            Err(error) if error.is::<NoRelatedFeed>() => viewer_pages = 1,
            Err(error) => return Err(error),
        }
    }
    // A stop requested during the viewer ends the run; no second search starts.
    if config.interrupt.is_triggered() {
        let mut report = first.unwrap_or_else(Report::new);
        report.stop = Stop::Interrupted;
        return Ok(report);
    }
    if !is_http(&seed.original) {
        return by_upload(image_id, seed, config, transport, progress, retry);
    }
    progress(Progress::UsingReverseSearch);
    // The viewer's page loads count toward the limit, but the fallback always
    // gets at least one page.
    let fallback = Config {
        max_pages: config.max_pages.saturating_sub(viewer_pages).max(1),
        ..config.clone()
    };
    let mut source = Source::similar_for(&seed.original, &config.domain)?;
    source.archive_seed = Some(image_id.to_owned());
    let second = archive_source(&source, &fallback, transport, progress, retry)?;
    Ok(match first {
        Some(mut report) => {
            report.absorb(second);
            report
        }
        None => second,
    })
}

/// Store a local picture in the archive at `config.output` (created if
/// needed) and return its image ID, for [`archive_similar`] or
/// [`archive_saved_similar_page`](crate::archive_saved_similar_page). The
/// same bytes are stored only once, so repeating this returns the same ID.
pub fn import_picture(path: impl AsRef<Path>, config: &Config) -> Result<String> {
    config.validate()?;
    let path = path.as_ref();
    let metadata = fs::metadata(path).with_context(|| format!("open {}", path.display()))?;
    anyhow::ensure!(metadata.is_file(), "{} is not a file", path.display());
    anyhow::ensure!(
        metadata.len() <= config.max_image_bytes() as u64,
        "the image is larger than max_image_mib"
    );
    let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let name = path
        .file_name()
        .map_or_else(|| "image".into(), |name| name.to_string_lossy());
    Archive::import_image(&config.output, &bytes, &name, config.offline)
}

/// Store a local picture in the archive and archive images similar to it.
/// Returns the picture's image ID with the report; the results are linked to
/// it, as with [`archive_similar`].
pub fn archive_similar_to_file(
    path: impl AsRef<Path>,
    config: &Config,
    progress: impl FnMut(Progress),
    retry: impl FnMut(&Challenge) -> bool,
) -> Result<(String, Report)> {
    let id = import_picture(path, config)?;
    let report = archive_similar(&id, None, config, progress, retry)?;
    Ok((id, report))
}

/// Upload the archived file, as the site's "search by image" form does, and
/// archive the similar results Yandex returns for it.
fn by_upload(
    image_id: &str,
    seed: &Seed,
    config: &Config,
    transport: &mut impl Transport,
    progress: &mut impl FnMut(Progress),
    retry: &mut impl FnMut(&Challenge) -> bool,
) -> Result<Report> {
    let original = fs::read(&seed.file).context("read the image to upload")?;
    // Large pictures are sent as a smaller JPEG copy; the archive keeps the original.
    let (bytes, mime) = match search_copy(&original).context("prepare the image to upload")? {
        Some(copy) => (copy, "image/jpeg"),
        None => (original, seed.mime.as_str()),
    };
    progress(Progress::UploadingImage);
    let upload = Source::upload_url(&config.domain)?;
    let mut retries = 0;
    // A CAPTCHA can be solved and the upload repeated, as for any request.
    let (response, body) = loop {
        let response = transport.post_image(&upload, &bytes, mime)?;
        let body = String::from_utf8_lossy(&response.body).into_owned();
        if !is_challenge(&response.url, &body) {
            break (response, body);
        }
        let challenge = Challenge {
            url: response.url.clone(),
            can_import_results: false,
        };
        if retries == MAX_CHALLENGE_RETRIES || !retry(&challenge) {
            return Err(challenge.into());
        }
        retries += 1;
    };
    response.check()?;
    let mut source = Source::uploaded(&response.url, &body)?;
    source.archive_seed = Some(image_id.to_owned());
    archive_source(&source, config, transport, progress, retry)
}
