//! The resumable on-disk archive: index, media files, and the offline gallery.

mod durable;
mod gallery;
mod import;
mod index;
mod manage;
mod media;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use self::{
    durable::{
        ensure_directory, lock_archive, remove_stale_staging, store_original, sync_directory,
    },
    gallery::{page_json, summary, write_html},
    index::{Alias, Entry, Index, read_index, write_index},
    media::extension,
};

pub(crate) use self::media::search_copy;

pub use self::{
    gallery::Summary,
    manage::Manage,
    media::{FileRules, ImageType, Inspection, inspect},
};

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

/// See [`Archive::seed`].
pub struct Seed {
    pub original: Url,
    pub text: Option<String>,
    /// The local file, which can be uploaded when the original is not public.
    pub file: PathBuf,
    pub mime: String,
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
                let index = Index {
                    version: 1,
                    source: source.to_string(),
                    entries: Vec::new(),
                    aliases: Vec::new(),
                    similar: BTreeMap::new(),
                };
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

    pub fn seed_original(dir: &Path, seed: &str) -> Result<Url> {
        Ok(Self::seed(dir, seed)?.original)
    }

    /// An archived image to search from: its original URL, and the search
    /// text of the results page it came from, when there was one.
    pub fn seed(dir: &Path, seed: &str) -> Result<Seed> {
        let index = read_index(dir).context("read the archive that holds the image")?;
        let image = find_seed(dir, &index, seed)?;
        let path = local_path(dir, image).context("seed image has no local file")?;
        Ok(Seed {
            original: Url::parse(&image.url).context("invalid original URL for archived seed")?,
            // The full text: the viewer's related images depend on the exact query.
            text: crate::gallery::query_text(&image.source),
            file: dir.join(path),
            mime: image.mime.clone(),
        })
    }

    pub fn bind_seed(&mut self, seed: &str) -> Result<()> {
        let entry = find_seed(&self.dir, &self.index, seed)?;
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
            if let Err(error) = write_index(&self.dir, &self.index) {
                self.rollback_relation(&id);
                return Err(error);
            }
            sync_directory(&self.dir)?;
            self.refresh_gallery()?;
        }
        Ok(())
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
        self.hashes.contains(&hash(bytes))
    }

    /// Checkpoint a new URL for content already indexed, without retaining or
    /// re-evaluating the original. Unknown content is not recorded.
    pub fn remember_duplicate(&mut self, url: &Url, bytes: &[u8]) -> Result<()> {
        let url = url_key(url);
        if self.urls.contains_key(url.as_str()) {
            return self.relate_known(&url);
        }
        let sha256 = hash(bytes);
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
        if let Err(error) = write_index(&self.dir, &self.index) {
            self.index.aliases.pop();
            if linked {
                self.rollback_relation(&sha256);
            }
            return Err(error);
        }
        self.urls.insert(url, sha256);
        sync_directory(&self.dir)?;
        self.refresh_gallery()
    }

    /// Save original bytes for keep/review, and durably publish the decision.
    /// Discard decisions are indexed without keeping the original file.
    pub fn record(
        &mut self,
        url: &Url,
        bytes: &[u8],
        info: Inspection,
        status: Disposition,
        notes: Vec<String>,
        evaluation: Option<Value>,
    ) -> Result<bool> {
        let url = url_key(url);
        if self.urls.contains_key(url.as_str()) {
            self.relate_known(&url)?;
            return Ok(false);
        }
        let sha256 = hash(bytes);
        if self.hashes.contains(&sha256) {
            self.remember_alias(url, sha256)?;
            return Ok(false);
        }
        let ext = extension(info.mime).context("unsupported inspection MIME type")?;
        let path = status
            .directory()
            .map(|dir| store_original(&self.dir, dir, &sha256, ext, bytes))
            .transpose()?;
        let url: String = url.into();
        self.index.entries.push(Entry {
            source: self.source.clone(),
            url: url.clone(),
            sha256: sha256.clone(),
            bytes: bytes.len(),
            mime: info.mime.into(),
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
        if let Err(error) = write_index(&self.dir, &self.index) {
            self.index.entries.pop();
            if linked {
                self.rollback_relation(&sha256);
            }
            return Err(error);
        }
        self.urls.insert(url, sha256.clone());
        self.hashes.insert(sha256);
        sync_directory(&self.dir)?;
        self.refresh_gallery()?;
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

fn find_seed<'a>(dir: &Path, index: &'a Index, seed: &str) -> Result<&'a Entry> {
    ensure!(
        seed.len() == 64 && seed.bytes().all(|b| b.is_ascii_hexdigit()),
        "an image ID is the image's 64-character SHA-256 hex digest"
    );
    index
        .entries
        .iter()
        .find(|entry| entry.sha256.eq_ignore_ascii_case(seed) && local_path(dir, entry).is_some())
        .context("the image is not in this archive (or its file was deleted)")
}

fn url_key(url: &Url) -> Url {
    let mut url = url.clone();
    url.set_fragment(None);
    url
}

fn hash(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for &byte in digest.iter() {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    hex
}

// Seed lookup and the offline gallery only accept files in the archive's
// expected layout, not arbitrary paths supplied by the index.
fn local_path<'a>(root: &Path, entry: &'a Entry) -> Option<&'a str> {
    let path = entry.path.as_deref()?;
    let (group, name) = path.split_once('/')?;
    if group != entry.status.directory()? {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    if ext != extension(&entry.mime)? {
        return None;
    }
    let (hash, serial) = stem
        .split_once('-')
        .map_or((stem, None), |(a, b)| (a, Some(b)));
    if hash != entry.sha256
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || serial.is_some_and(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    if !fs::symlink_metadata(root.join(group)).ok()?.is_dir()
        || !fs::symlink_metadata(root.join(path)).ok()?.is_file()
    {
        return None;
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::{index::INDEX_NAME, media::tests::raster_fixture};
    use crate::gallery::{HTML_NAME, embedded_data};
    use image::ImageFormat;

    #[test]
    fn publishes_empty_and_incremental_index_and_preserves_originals_on_collision() {
        let dir = tempfile::tempdir().unwrap();
        let source = Url::parse("https://example.com/search").unwrap();
        let url = Url::parse("https://example.com/not-a-png.jpg#first").unwrap();
        let other_url = Url::parse("https://other.example/same-image").unwrap();
        let third_url = Url::parse("https://third.example/same-image").unwrap();
        let bytes = raster_fixture(ImageFormat::Png, 2);
        let rules = FileRules::default();
        let mut archive = Archive::open(dir.path(), &source, false).unwrap();
        assert!(read_index(dir.path()).unwrap().entries.is_empty());
        assert!(Archive::open(dir.path(), &source, false).is_err());

        let group = dir.path().join("images");
        fs::create_dir(&group).unwrap();
        let occupied = group.join(format!("{}.png", hash(&bytes)));
        fs::write(&occupied, b"do not overwrite").unwrap();
        assert!(
            archive
                .record(
                    &url,
                    &bytes,
                    inspect(&bytes, &rules).unwrap(),
                    Disposition::Keep,
                    vec![],
                    None
                )
                .unwrap()
        );
        assert!(
            !archive
                .record(
                    &other_url,
                    &bytes,
                    inspect(&bytes, &rules).unwrap(),
                    Disposition::Review,
                    vec![],
                    None
                )
                .unwrap()
        );
        assert!(archive.remember_duplicate(&third_url, b"unknown").is_err());
        archive.remember_duplicate(&third_url, &bytes).unwrap();
        archive.remember_duplicate(&third_url, &bytes).unwrap();
        assert!(archive.seen_url(&Url::parse("https://example.com/not-a-png.jpg").unwrap()));
        let index = read_index(dir.path()).unwrap();
        assert_eq!(index.entries.len(), 1);
        assert_eq!(index.aliases.len(), 2);
        assert_eq!(index.aliases[1].url, third_url.as_str());
        assert_eq!(index.aliases[1].sha256, index.entries[0].sha256);
        let entry = &index.entries[0];
        assert_eq!(entry.sha256, hash(&bytes));
        assert!(entry.path.as_ref().unwrap().ends_with("-1.png"));
        assert_eq!(
            fs::read(dir.path().join(entry.path.as_ref().unwrap())).unwrap(),
            bytes
        );
        assert_eq!(fs::read(occupied).unwrap(), b"do not overwrite");
        archive.finish().unwrap();
        assert!(!dir.path().join(HTML_NAME).exists());
        drop(archive);

        let archive = Archive::open(dir.path(), &source, false).unwrap();
        assert!(archive.seen_url(&url));
        assert!(archive.seen_url(&other_url));
        assert!(archive.seen_url(&third_url));
        assert!(archive.seen_content(&bytes));
    }

    #[test]
    fn offline_gallery_embeds_metadata_safely_and_links_only_local_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = Url::parse("https://example.com/?x=1&y=2").unwrap();
        let url = Url::parse("javascript:alert(1)").unwrap();
        let discard_url = Url::parse("https://example.com/discard").unwrap();
        let bytes = raster_fixture(ImageFormat::Png, 1);
        let discarded = raster_fixture(ImageFormat::Png, 2);
        let rules = FileRules::default();
        let mut archive = Archive::open(dir.path(), &source, true).unwrap();
        let path = dir.path().join(HTML_NAME);
        let live = embedded_data(&fs::read_to_string(&path).unwrap());
        assert_eq!(live["live"], true);
        assert_eq!(live["items"], serde_json::json!([]));
        archive
            .record(
                &url,
                &bytes,
                inspect(&bytes, &rules).unwrap(),
                Disposition::Review,
                vec!["<script>alert('x')</script>".into()],
                Some(serde_json::json!({"text": "</pre>"})),
            )
            .unwrap();
        // Each checkpoint refreshes the gallery before the run finishes.
        let checkpoint = embedded_data(&fs::read_to_string(&path).unwrap());
        assert_eq!(checkpoint["items"].as_array().unwrap().len(), 1);
        archive
            .record(
                &discard_url,
                &discarded,
                inspect(&discarded, &rules).unwrap(),
                Disposition::Discard,
                vec![],
                None,
            )
            .unwrap();
        let mut index = read_index(dir.path()).unwrap();
        assert!(index.entries[1].path.is_none());
        assert!(archive.seen_content(&discarded));
        archive.finish().unwrap();
        drop(archive);
        let html = fs::read_to_string(&path).unwrap();
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("</pre>"));
        let data = embedded_data(&html);
        assert_eq!(data["live"], false);
        assert_eq!(data["source"], "https://example.com/?x=1&y=2");
        let items = data["items"].as_array().unwrap();
        assert_eq!(items[0]["path"], format!("review/{}.png", hash(&bytes)));
        assert_eq!(items[0]["notes"][0], "<script>alert('x')</script>");
        assert!(items[0]["evaluation"].as_str().unwrap().contains("</pre>"));
        // A non-HTTP original cannot be reverse-searched; discarded entries have no file.
        assert!(items[0]["command"].is_null());
        assert!(items[1]["path"].is_null());
        assert!(html.contains(r#"<dialog id="viewer""#));

        index.entries[0].path = Some("review/../../outside.png".into());
        write_index(dir.path(), &index).unwrap();
        fs::remove_file(&path).unwrap();
        Archive::generate_offline(dir.path()).unwrap();
        let html = fs::read_to_string(path).unwrap();
        assert!(!html.contains("outside.png"));
        assert!(embedded_data(&html)["items"][0]["path"].is_null());
    }

    #[test]
    fn managing_moves_between_folders_and_deletes_without_forgetting_the_url() {
        let dir = tempfile::tempdir().unwrap();
        let source = Url::parse("https://example.com/").unwrap();
        let url = Url::parse("https://example.com/a.png").unwrap();
        let bytes = raster_fixture(ImageFormat::Png, 1);
        let mut archive = Archive::open(dir.path(), &source, true).unwrap();
        archive
            .record(
                &url,
                &bytes,
                inspect(&bytes, &FileRules::default()).unwrap(),
                Disposition::Keep,
                vec![],
                None,
            )
            .unwrap();
        let id = hash(&bytes);
        assert!(Archive::manage(dir.path(), &id, Manage::Review).is_err());
        archive.finish().unwrap();
        drop(archive);

        let moved = Archive::manage(dir.path(), &id, Manage::Review).unwrap();
        let review = format!("review/{id}.png");
        assert_eq!(moved.path.as_deref(), Some(review.as_str()));
        assert_eq!(fs::read(dir.path().join(&review)).unwrap(), bytes);
        assert!(!dir.path().join(format!("images/{id}.png")).exists());
        let html = fs::read_to_string(dir.path().join(HTML_NAME)).unwrap();
        assert_eq!(embedded_data(&html)["items"][0]["path"], review);

        let deleted = Archive::manage(dir.path(), &id, Manage::Delete).unwrap();
        assert_eq!((deleted.status, deleted.path), ("discard", None));
        assert!(!dir.path().join(&review).exists());
        assert!(Archive::manage(dir.path(), &id, Manage::Keep).is_err());
        let archive = Archive::open(dir.path(), &source, false).unwrap();
        assert!(archive.seen_url(&url));
    }

    #[test]
    fn opening_removes_staging_files_left_by_a_killed_writer() {
        let dir = tempfile::tempdir().unwrap();
        let source = Url::parse("https://example.com/").unwrap();
        let stale = dir.path().join(".archive-999-0.tmp");
        let unrelated = dir.path().join("notes.tmp");
        fs::write(&stale, b"partial").unwrap();
        fs::write(&unrelated, b"keep").unwrap();
        drop(Archive::open(dir.path(), &source, false).unwrap());
        assert!(!stale.exists());
        assert!(unrelated.exists());
    }

    #[test]
    fn refuses_to_replace_an_unreadable_index() {
        let dir = tempfile::tempdir().unwrap();
        let source = Url::parse("https://example.com/").unwrap();
        let path = dir.path().join(INDEX_NAME);
        fs::write(&path, b"{broken").unwrap();
        assert!(Archive::open(dir.path(), &source, true).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{broken");
    }

    #[test]
    fn sha256_ids_keep_the_existing_lowercase_hex_encoding() {
        assert_eq!(
            hash(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
