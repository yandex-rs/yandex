//! Build the offline gallery from the index and publish it atomically.

use std::{
    collections::{BTreeMap, HashSet},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::Result;
use url::Url;

use crate::gallery::{HTML_NAME, Item, Page, render, similar_command};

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
            let searchable = path.is_some()
                && Url::parse(&entry.url).is_ok_and(|url| crate::discovery::is_http(&url));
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
