//! Build the offline gallery from the index and publish it atomically.

use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use url::Url;

use serde::Serialize;

use crate::gallery::{HTML_NAME, Item, Page, gallery_title, render, similar_command};

use super::{
    durable::{atomic_write, sync_directory},
    index::Index,
    local_path,
};

/// Publish `index.html`. `live` marks a checkpoint written while a run is in progress.
pub(super) fn write_html(dir: &Path, index: &Index, live: bool) -> Result<()> {
    let html = render(&build_page(dir, index, live)?)?;
    atomic_write(dir, HTML_NAME, |out| Ok(out.write_all(html.as_bytes())?))?;
    sync_directory(dir)
}

/// The gallery data as JSON, for a served page to refresh without reloading.
pub(super) fn page_json(dir: &Path, index: &Index) -> Result<String> {
    Ok(serde_json::to_string(&build_page(dir, index, false)?)?)
}

fn build_page<'a>(dir: &Path, index: &'a Index, live: bool) -> Result<Page<'a>> {
    let evaluations = index
        .entries
        .iter()
        .map(|entry| {
            entry
                .evaluation
                .as_ref()
                .map(serde_json::to_string_pretty)
                .transpose()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let items: Vec<_> = index
        .entries
        .iter()
        .zip(evaluations)
        .map(|(entry, evaluation)| {
            let path = local_path(dir, entry);
            // Public originals are searched by URL; uploads by their local file.
            let searchable = path.is_some()
                && Url::parse(&entry.url).is_ok_and(|url| {
                    crate::discovery::is_http(&url) || url.scheme() == super::import::UPLOAD_SCHEME
                });
            Item {
                id: &entry.sha256,
                path,
                width: entry.width,
                height: entry.height,
                status: entry.status.as_str(),
                format: entry.mime.strip_prefix("image/").unwrap_or(&entry.mime),
                kind: entry.image_type.as_str(),
                bytes: entry.bytes,
                source: &entry.source,
                url: &entry.url,
                notes: entry
                    .reasons
                    .iter()
                    .chain(&entry.notes)
                    .map(String::as_str)
                    .collect(),
                evaluation,
                command: searchable.then(|| similar_command(&entry.sha256)),
            }
        })
        .collect();
    let available: HashSet<&str> = items
        .iter()
        .filter(|item| item.path.is_some())
        .map(|item| item.id)
        .collect();
    let similar: BTreeMap<&str, Vec<&str>> = index
        .similar
        .iter()
        .filter(|(seed, _)| available.contains(seed.as_str()))
        .filter_map(|(seed, targets)| {
            let mut seen = HashSet::new();
            let targets: Vec<_> = targets
                .iter()
                .map(String::as_str)
                .filter(|&target| {
                    target != seed.as_str() && available.contains(target) && seen.insert(target)
                })
                .collect();
            (!targets.is_empty()).then_some((seed.as_str(), targets))
        })
        .collect();
    Ok(Page {
        source: &index.source,
        generated: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs()),
        live,
        items,
        similar,
    })
}

/// A short description of an archive, for the library page of `yandex --serve`.
#[derive(Debug, Serialize)]
pub struct Summary {
    /// The search text, when the archive came from a text search.
    pub title: Option<String>,
    pub source: String,
    pub images: usize,
    pub review: usize,
    pub discarded: usize,
    /// Images with linked similar images.
    pub similar: usize,
    /// The newest local file, relative to the archive.
    pub cover: Option<String>,
}

pub(super) fn summary(dir: &Path, index: &Index) -> Summary {
    let local: Vec<_> = index
        .entries
        .iter()
        .filter_map(|entry| local_path(dir, entry).map(|path| (entry, path)))
        .collect();
    let cover = local
        .iter()
        .rev()
        .find(|(entry, _)| entry.status == super::Disposition::Keep)
        .or_else(|| local.last())
        .map(|(_, path)| (*path).to_owned());
    Summary {
        title: gallery_title(&index.source),
        source: index.source.clone(),
        images: local.len(),
        review: index
            .entries
            .iter()
            .filter(|entry| entry.status == super::Disposition::Review)
            .count(),
        discarded: index
            .entries
            .iter()
            .filter(|entry| entry.status == super::Disposition::Discard)
            .count(),
        similar: index
            .similar
            .values()
            .filter(|targets| !targets.is_empty())
            .count(),
        cover,
    }
}
