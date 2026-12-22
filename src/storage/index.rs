//! The archive index file.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, Write},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use super::{Disposition, Format, INDEX_NAME, durable::atomic_write, media::ImageType};

#[derive(Serialize, Deserialize)]
pub(super) struct Entry {
    pub(super) source: String,
    pub(super) url: String,
    pub(super) sha256: String,
    pub(super) bytes: usize,
    pub(super) mime: Format,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) image_type: ImageType,
    pub(super) status: Disposition,
    pub(super) path: Option<String>,
    pub(super) reasons: Vec<String>,
    pub(super) notes: Vec<String>,
    pub(super) evaluation: Option<Value>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Alias {
    pub(super) source: String,
    pub(super) url: String,
    pub(super) sha256: String,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Index {
    pub(super) version: u32,
    pub(super) source: String,
    pub(super) entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) aliases: Vec<Alias>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) similar: BTreeMap<String, Vec<String>>,
}

const VERSION: u32 = 1;

impl Index {
    /// An empty index for an archive started from `source`.
    pub(super) fn new(source: &Url) -> Self {
        Self {
            version: VERSION,
            source: source.to_string(),
            entries: Vec::new(),
            aliases: Vec::new(),
            similar: BTreeMap::new(),
        }
    }
}

pub(super) fn read_index(dir: &Path) -> Result<Index> {
    let path = dir.join(INDEX_NAME);
    ensure!(
        fs::symlink_metadata(&path)?.is_file(),
        "archive index is not a regular file"
    );
    let index: Index = serde_json::from_reader(BufReader::new(File::open(&path)?))
        .with_context(|| format!("read {}", path.display()))?;
    ensure!(
        index.version == VERSION,
        "unsupported archive index version {}",
        index.version
    );
    Ok(index)
}

pub(super) fn write_index(dir: &Path, index: &Index) -> Result<()> {
    atomic_write(dir, INDEX_NAME, |out| {
        serde_json::to_writer_pretty(&mut *out, index)?;
        writeln!(out)?;
        Ok(())
    })
}
