//! The resumable on-disk archive: index, media files, and the offline gallery.

mod durable;
mod format;
mod gallery;
mod import;
mod index;
mod layout;
mod manage;
mod media;
mod search_copy;

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use self::{
    durable::{
        ensure_directory, lock_archive, remove_stale_staging, store_original, sync_directory,
    },
    gallery::{page_json, summary, write_html},
    index::{Alias, Entry, Index, read_index, write_index},
    layout::is_image_id,
};
use crate::{discovery::search_text, hex};

pub(crate) use self::{
    format::Format,
    gallery::Summary,
    layout::{INDEX_NAME, MediaPath, UPLOAD_SCHEME},
    manage::Manage,
    media::{Inspection, inspect},
    search_copy::search_copy,
};

pub use self::media::FileRules;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    Keep,
    Review,
    Discard,
}

impl Disposition {
    fn directory(self) -> Option<&'static str> {
        match self {
            Self::Keep => Some("images"),
            Self::Review => Some("review"),
            Self::Discard => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Review => "review",
            Self::Discard => "discard",
        }
    }
}

/// What the archive does with a new original, and why.
pub struct Decision {
    pub status: Disposition,
    pub notes: Vec<String>,
    pub evaluation: Option<Value>,
}

impl Decision {
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.notes.push(note.into());
        self
    }
}

impl From<Disposition> for Decision {
    fn from(status: Disposition) -> Self {
        Self {
            status,
            notes: Vec::new(),
            evaluation: None,
        }
    }
}

/// See [`Archive::seed`].
pub struct Seed {
    /// The image ID as the index stores it.
    pub id: String,
    pub original: Url,
    pub text: Option<String>,
    /// The local file, which can be uploaded when the original is not public.
    pub file: PathBuf,
    pub format: Format,
}

/// A resumable archive. Holds an exclusive advisory lock until dropped.
pub struct Archive {
    dir: PathBuf,
    source: String,
    offline: bool,
    index: Index,
    urls: HashMap<String, String>,
    hashes: HashSet<String>,
    seed: Option<String>,
    linked: HashSet<String>,
    _lock: File,
}

impl Archive {
    pub fn open(dir: &Path, source: &Url, offline: bool) -> Result<Self> {
        ensure_directory(&std::path::absolute(dir)?)
            .with_context(|| format!("create archive {}", dir.display()))?;
        let dir = dir.canonicalize()?;
        let lock = lock_archive(&dir)?;
        remove_stale_staging(&dir);
        let index = match read_index(&dir) {
            Err(error)
                if error
                    .downcast_ref::<io::Error>()
                    .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                let index = Index::new(source);
                write_index(&dir, &index)?;
                sync_directory(&dir)?;
                index
            }
            result => result?,
        };
        let urls = index
            .entries
            .iter()
            .map(|entry| (entry.url.clone(), entry.sha256.clone()))
            .chain(
                index
                    .aliases
                    .iter()
                    .map(|alias| (alias.url.clone(), alias.sha256.clone())),
            )
            .collect();
        let hashes = index
            .entries
            .iter()
            .map(|entry| entry.sha256.clone())
            .collect();
        let archive = Self {
            dir,
            source: source.to_string(),
            offline,
            index,
            urls,
            hashes,
            seed: None,
            linked: HashSet::new(),
            _lock: lock,
        };
        archive.refresh_gallery()?;
        Ok(archive)
    }

    /// Keep the offline gallery in step with each index checkpoint, so a
    /// browser refresh shows progress and an interrupted run leaves a usable page.
    fn refresh_gallery(&self) -> Result<()> {
        if self.offline {
            write_html(&self.dir, &self.index, true)?;
        }
        Ok(())
    }

    pub fn seen_url(&self, url: &Url) -> bool {
        self.urls.contains_key(url_key(url).as_str())
    }

    /// An archived image to search from: its original URL, and the search
    /// text of the results page it came from, when there was one.
    pub fn seed(dir: &Path, seed: &str) -> Result<Seed> {
        let index = read_index(dir).context("read the archive that holds the image")?;
        let (image, path) = find_seed(dir, &index, seed)?;
        Ok(Seed {
            id: image.sha256.clone(),
            original: Url::parse(&image.url).context("invalid original URL for archived seed")?,
            // The full text: the viewer's related images depend on the exact query.
            text: Url::parse(&image.source)
                .ok()
                .and_then(|source| search_text(&source)),
            file: dir.join(path),
            format: image.mime,
        })
    }

    pub fn bind_seed(&mut self, seed: &str) -> Result<()> {
        let (entry, _) = find_seed(&self.dir, &self.index, seed)?;
        self.linked = self
            .index
            .similar
            .get(&entry.sha256)
            .into_iter()
            .flatten()
            .cloned()
            .collect();
        self.seed = Some(entry.sha256.clone());
        Ok(())
    }

    /// Relate a known archived original or alias without downloading it again.
    pub fn relate_known(&mut self, url: &Url) -> Result<()> {
        if self.seed.is_none() {
            return Ok(());
        }
        if let Some(id) = self.urls.get(url_key(url).as_str()).cloned()
            && self.push_relation(&id)
        {
            self.checkpoint(|archive| archive.rollback_relation(&id))?;
        }
        Ok(())
    }

    /// Durably publish a change just made to the in-memory index and refresh
    /// the gallery. `undo` reverts the change if the index cannot be written,
    /// so memory never gets ahead of the disk.
    fn checkpoint(&mut self, undo: impl FnOnce(&mut Self)) -> Result<()> {
        if let Err(error) = write_index(&self.dir, &self.index) {
            undo(self);
            return Err(error);
        }
        sync_directory(&self.dir)?;
        self.refresh_gallery()
    }

    fn push_relation(&mut self, id: &str) -> bool {
        let Some(seed) = self.seed.as_ref().filter(|seed| seed.as_str() != id) else {
            return false;
        };
        if !self.linked.insert(id.to_owned()) {
            return false;
        }
        self.index
            .similar
            .entry(seed.clone())
            .or_default()
            .push(id.to_owned());
        true
    }

    fn rollback_relation(&mut self, id: &str) {
        self.linked.remove(id);
        let seed = self.seed.as_ref().expect("a relation requires a seed");
        if let Some(related) = self.index.similar.get_mut(seed) {
            related.pop();
            if related.is_empty() {
                self.index.similar.remove(seed);
            }
        }
    }

    pub fn seen_content(&self, bytes: &[u8]) -> bool {
        self.hashes.contains(&hex::sha256(bytes))
    }

    /// Checkpoint a new URL for content already indexed, without retaining or
    /// re-evaluating the original. Unknown content is not recorded.
    pub fn remember_duplicate(&mut self, url: &Url, bytes: &[u8]) -> Result<()> {
        let url = url_key(url);
        if self.urls.contains_key(url.as_str()) {
            return self.relate_known(&url);
        }
        let sha256 = hex::sha256(bytes);
        ensure!(
            self.hashes.contains(&sha256),
            "duplicate content is not indexed"
        );
        self.remember_alias(url, sha256)
    }

    fn remember_alias(&mut self, url: Url, sha256: String) -> Result<()> {
        let url: String = url.into();
        self.index.aliases.push(Alias {
            source: self.source.clone(),
            url: url.clone(),
            sha256: sha256.clone(),
        });
        let linked = self.push_relation(&sha256);
        self.checkpoint(|archive| {
            archive.index.aliases.pop();
            if linked {
                archive.rollback_relation(&sha256);
            }
        })?;
        self.urls.insert(url, sha256);
        Ok(())
    }

    /// Save original bytes for keep/review, and durably publish the decision.
    /// Discard decisions are indexed without keeping the original file.
    pub fn record(
        &mut self,
        url: &Url,
        bytes: &[u8],
        info: Inspection,
        decision: Decision,
    ) -> Result<bool> {
        let url = url_key(url);
        if self.urls.contains_key(url.as_str()) {
            self.relate_known(&url)?;
            return Ok(false);
        }
        let sha256 = hex::sha256(bytes);
        if self.hashes.contains(&sha256) {
            self.remember_alias(url, sha256)?;
            return Ok(false);
        }
        let Decision {
            status,
            notes,
            evaluation,
        } = decision;
        let path = status
            .directory()
            .map(|group| store_original(&self.dir, group, &sha256, info.format, bytes))
            .transpose()?;
        let url: String = url.into();
        self.index.entries.push(Entry {
            source: self.source.clone(),
            url: url.clone(),
            sha256: sha256.clone(),
            bytes: bytes.len(),
            mime: info.format,
            width: info.width,
            height: info.height,
            image_type: info.image_type,
            status,
            path,
            reasons: info.reasons,
            notes,
            evaluation,
        });
        let linked = self.push_relation(&sha256);
        self.checkpoint(|archive| {
            archive.index.entries.pop();
            if linked {
                archive.rollback_relation(&sha256);
            }
        })?;
        self.urls.insert(url, sha256.clone());
        self.hashes.insert(sha256);
        Ok(true)
    }

    /// Render the optional local viewer from the current index.
    pub fn finish(&self) -> Result<()> {
        if self.offline {
            write_html(&self.dir, &self.index, false)?;
        }
        Ok(())
    }

    /// The current gallery data as JSON. Reads the published index without
    /// locking, so it also works while a run is adding images.
    pub fn gallery_data(dir: &Path) -> Result<String> {
        page_json(dir, &read_index(dir)?)
    }

    /// Counts and a cover image for a library listing. Reads without locking.
    pub fn summary(dir: &Path) -> Result<Summary> {
        Ok(summary(dir, &read_index(dir)?))
    }

    /// Rebuild the offline viewer without contacting the source.
    pub fn generate_offline(dir: &Path) -> Result<()> {
        let dir = dir.canonicalize()?;
        let _lock = lock_archive(&dir)?;
        write_html(&dir, &read_index(&dir)?, false)
    }
}

/// The image with this ID and its local file, relative to the archive.
fn find_seed<'a>(dir: &Path, index: &'a Index, id: &str) -> Result<(&'a Entry, &'a str)> {
    ensure!(
        is_image_id(id),
        "an image ID is the image's 64-character SHA-256 hex digest"
    );
    index
        .entries
        .iter()
        .filter(|entry| entry.sha256.eq_ignore_ascii_case(id))
        .find_map(|entry| Some((entry, local_path(dir, entry)?)))
        .context("the image is not in this archive (or its file was deleted)")
}

fn url_key(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

// Seed lookup and the offline gallery only accept files in the archive's
// expected layout, not arbitrary paths supplied by the index.
fn local_path<'a>(root: &Path, entry: &'a Entry) -> Option<&'a str> {
    let path = entry.path.as_deref()?;
    let media = MediaPath::parse(path)?;
    let expected = MediaPath {
        status: entry.status,
        id: &entry.sha256,
        format: entry.mime,
    };
    let group = root.join(entry.status.directory()?);
    let is_local = media == expected
        && fs::symlink_metadata(group).ok()?.is_dir()
        && fs::symlink_metadata(root.join(path)).ok()?.is_file();
    is_local.then_some(path)
}

#[cfg(test)]
mod tests;
