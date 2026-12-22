//! What one invocation archives.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use yandex::{Config, Observer, Report};

use crate::cli::Cli;

#[derive(Clone, Copy)]
pub(crate) enum Operation<'a> {
    /// A text query or a Yandex Images URL.
    Search(&'a str),
    /// Images similar to an archived one, optionally from a given results URL.
    Similar {
        seed: &'a str,
        results_url: Option<&'a str>,
    },
    /// Images similar to a picture on this computer.
    Picture(&'a Path),
}

/// A results page saved in the browser, and the address it was saved from.
pub(crate) struct SavedPage {
    pub(crate) url: String,
    pub(crate) html: PathBuf,
}

impl<'a> Operation<'a> {
    pub(crate) fn from_cli(cli: &'a Cli) -> Result<Self> {
        let input = cli.input.as_deref();
        if let Some(file) = &cli.similar_to_file {
            return Ok(Self::Picture(file));
        }
        if let Some(seed) = &cli.similar_to {
            return Ok(Self::Similar {
                seed,
                results_url: input,
            });
        }
        input
            .map(Self::Search)
            .context("expected a text query or Yandex Images URL")
    }

    /// Archive from Yandex over HTTP.
    pub(crate) fn online(self, config: &Config, observer: &mut impl Observer) -> Result<Report> {
        match self {
            Self::Search(input) => yandex::archive(input, config, observer),
            Self::Similar { seed, results_url } => {
                yandex::archive_similar(seed, results_url, config, observer)
            }
            Self::Picture(file) => {
                // Show the ID before searching: a saved results page for this
                // picture is imported with `--similar-to <ID> --from-html`.
                let id = yandex::import_picture(file, config)?;
                eprintln!("yandex: the picture is image {id}");
                yandex::archive_similar(&id, None, config, observer)
            }
        }
    }

    /// Archive from a page saved in the browser, linked to the same image.
    pub(crate) fn import(
        self,
        page: &SavedPage,
        config: &Config,
        observer: &mut impl Observer,
    ) -> Result<Report> {
        let picture;
        let seed = match self {
            Self::Search(_) => None,
            Self::Similar { seed, .. } => Some(seed),
            Self::Picture(file) => {
                // Already stored by the online run; this only looks up its ID.
                picture = yandex::import_picture(file, config)?;
                Some(picture.as_str())
            }
        };
        yandex::archive_saved_page(&page.url, &page.html, seed, config, observer)
    }
}
