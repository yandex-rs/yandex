//! The library: every archive in the served folder, and names for new ones.

use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::Serialize;

use crate::{
    gallery::{SHARED_SCRIPT, SHARED_STYLE, favicon, fill, query_title, script_hash},
    storage::{Archive, INDEX_NAME, Summary},
};

/// The URL name of an archive stored directly in the served folder.
pub(super) const ROOT: &str = "~";

const TEMPLATE: &str = include_str!("library/page.html");
const STYLE: &str = include_str!("library/library.css");
const SCRIPT: &str = include_str!("library/library.js");
const MAX_NAME: usize = 48;

/// One gallery in the library listing.
#[derive(Debug, Serialize)]
pub(super) struct Gallery {
    pub(super) name: String,
    /// Unix seconds when its index last changed.
    pub(super) updated: u64,
    #[serde(flatten)]
    pub(super) summary: Summary,
}

pub(super) struct Library {
    root: PathBuf,
}

impl Library {
    pub(super) fn new(root: PathBuf) -> Self {
        Self { root }
    }

    /// The served folder itself, if it is an archive, then each archive
    /// folder inside it, most recently updated first.
    pub(super) fn galleries(&self) -> Vec<Gallery> {
        let mut names = vec![ROOT.to_owned()];
        if let Ok(entries) = fs::read_dir(&self.root) {
            names.extend(
                entries
                    .flatten()
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .filter_map(|entry| entry.file_name().into_string().ok())
                    .filter(|name| valid_name(name)),
            );
        }
        let mut galleries: Vec<_> = names
            .into_iter()
            .filter_map(|name| {
                let dir = self.resolve(&name)?;
                let summary = Archive::summary(&dir).ok()?;
                Some(Gallery {
                    updated: modified(&dir.join(INDEX_NAME)),
                    name,
                    summary,
                })
            })
            .collect();
        galleries.sort_by(|a, b| b.updated.cmp(&a.updated).then(a.name.cmp(&b.name)));
        galleries
    }

    /// The folder of an existing archive, by its URL name.
    pub(super) fn resolve(&self, name: &str) -> Option<PathBuf> {
        let dir = if name == ROOT {
            self.root.clone()
        } else if valid_name(name) {
            self.root.join(name)
        } else {
            return None;
        };
        fs::symlink_metadata(dir.join(INDEX_NAME))
            .is_ok_and(|metadata| metadata.is_file())
            .then_some(dir)
    }

    /// A new, unused folder name from the requested name or the query.
    pub(super) fn new_name(&self, requested: Option<&str>, query: &str) -> String {
        let base = requested
            .map(slugify)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                let text = query_title(query).unwrap_or_else(|| query.to_owned());
                Some(slugify(&text)).filter(|name| !name.is_empty() && !text.contains("://"))
            })
            .unwrap_or_else(|| "gallery".to_owned());
        (1..)
            .map(|n| {
                if n == 1 {
                    base.clone()
                } else {
                    format!("{base}-{n}")
                }
            })
            .find(|name| !self.root.join(name).exists())
            .expect("an unbounded range always has a free name")
    }

    pub(super) fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

/// Names the server lists and accepts: one plain path segment.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 100
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Lowercase letters and digits joined by single hyphens, in any script.
fn slugify(text: &str) -> String {
    let mut slug = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.chars().count() >= MAX_NAME {
            break;
        }
    }
    slug.trim_end_matches('-').to_owned()
}

fn modified(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// The library page, which exists only while the server runs.
pub(super) fn page(token: &str) -> anyhow::Result<String> {
    let style = format!("{SHARED_STYLE}{STYLE}");
    let script =
        format!("(() => {{\n'use strict';\n{SHARED_SCRIPT}{SCRIPT}}})();\n").replace("\r\n", "\n");
    let hash = script_hash(&script);
    let favicon = favicon();
    fill(TEMPLATE, |key| {
        Some(match key {
            "style" => &style,
            "script" => &script,
            "script_hash" => &hash,
            "favicon" => &favicon,
            "token" => token,
            _ => return None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_segments_and_new_names_are_unique() {
        for name in ["nature", "макро-природа", "a_b.c", "2024"] {
            assert!(valid_name(name), "{name}");
        }
        for name in ["", ".hidden", "..", "a/b", "a b", "a\\b", "%2e%2e"] {
            assert!(!valid_name(name), "{name}");
        }
        assert_eq!(
            slugify("  Macro photography: Nature! "),
            "macro-photography-nature"
        );
        assert_eq!(slugify("Макро природа"), "макро-природа");

        let temp = tempfile::tempdir().unwrap();
        let library = Library::new(temp.path().to_owned());
        assert_eq!(library.new_name(None, "Macro nature"), "macro-nature");
        fs::create_dir(temp.path().join("macro-nature")).unwrap();
        assert_eq!(library.new_name(None, "Macro nature"), "macro-nature-2");
        assert_eq!(library.new_name(Some("  My Set "), "x"), "my-set");
        assert_eq!(
            library.new_name(None, "https://yandex.com/images/search?text=Red+fox"),
            "red-fox"
        );
        assert_eq!(
            library.new_name(None, "https://yandex.com/images/search?rpt=imageview"),
            "gallery"
        );
        assert!(library.resolve("macro-nature").is_none());
        assert!(library.resolve("../etc").is_none());
    }
}
