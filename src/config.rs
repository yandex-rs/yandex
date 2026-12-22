use std::{path::PathBuf, time::Duration};

use anyhow::{Result, ensure};
use serde::Deserialize;

use crate::{Interrupt, evaluation::EvaluationConfig, storage::FileRules};

pub(crate) const DEFAULT_LIMIT: usize = 100;
pub(crate) const DEFAULT_MAX_PAGES: usize = 2;

/// Policy for images that fail local rules or evaluation.
#[derive(Debug, Clone, Copy, Default, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Rejection {
    /// Retain the original under `review/`.
    #[default]
    Review,
    /// Log the decision without retaining the image.
    Discard,
}

/// Search filters sent to Yandex; these are not download rules.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SearchFilters {
    pub orientation: Option<String>,
    pub kind: Option<String>,
    pub color: Option<String>,
    pub size: Option<String>,
    pub format: Option<String>,
}

impl SearchFilters {
    /// The configured filters as Yandex query parameters.
    pub(crate) fn params(&self) -> impl Iterator<Item = (&'static str, &str)> {
        [
            ("iorient", &self.orientation),
            ("type", &self.kind),
            ("icolor", &self.color),
            ("isize", &self.size),
            ("itype", &self.format),
        ]
        .into_iter()
        .filter_map(|(key, value)| Some((key, value.as_deref()?)))
    }
}

/// Archive settings, constructible in Rust or deserializable from TOML.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub output: PathBuf,
    pub domain: String,
    pub limit: usize,
    pub max_pages: usize,
    pub max_image_mib: usize,
    pub timeout_secs: u64,
    pub request_delay_ms: u64,
    pub offline: bool,
    pub search: SearchFilters,
    pub files: FileRules,
    pub nonconforming: Rejection,
    pub evaluation: Option<EvaluationConfig>,
    pub evaluation_rejected: Rejection,
    pub evaluation_failed: Rejection,
    /// Stop the run at the next safe point when triggered. Not read from TOML.
    #[serde(skip)]
    pub interrupt: Interrupt,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            output: PathBuf::from("yandex-archive"),
            domain: "yandex.com".into(),
            limit: DEFAULT_LIMIT,
            max_pages: DEFAULT_MAX_PAGES,
            max_image_mib: 64,
            timeout_secs: 30,
            request_delay_ms: 500,
            offline: false,
            search: SearchFilters::default(),
            files: FileRules::default(),
            nonconforming: Rejection::Review,
            evaluation: None,
            evaluation_rejected: Rejection::Review,
            evaluation_failed: Rejection::Review,
            interrupt: Interrupt::default(),
        }
    }
}

impl Config {
    /// Parse TOML, filling omitted values with the default settings.
    pub fn from_toml(text: &str) -> Result<Self> {
        Ok(toml::from_str(text)?)
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            (1..=100_000).contains(&self.limit),
            "limit must be 1–100000"
        );
        ensure!(
            (1..=1_000).contains(&self.max_pages),
            "max_pages must be 1–1000"
        );
        ensure!(
            (1..=128).contains(&self.max_image_mib),
            "max_image_mib must be 1–128"
        );
        ensure!(
            (1..=300).contains(&self.timeout_secs),
            "timeout_secs must be 1–300"
        );
        ensure!(
            self.request_delay_ms <= 60_000,
            "request_delay_ms must be 0–60000"
        );
        for (name, min, max) in [
            ("width", self.files.min_width, self.files.max_width),
            ("height", self.files.min_height, self.files.max_height),
        ] {
            ensure!(
                min != Some(0) && max != Some(0) && !min.zip(max).is_some_and(|(a, b)| a > b),
                "files: invalid {name} bounds"
            );
        }
        Ok(())
    }

    pub(crate) fn timeout(&self) -> Duration {
        Duration::from_secs(self.timeout_secs)
    }

    /// The largest original or uploaded picture accepted, in bytes.
    pub(crate) fn max_image_bytes(&self) -> usize {
        self.max_image_mib * 1024 * 1024
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_example_uses_safe_defaults() {
        let example = Config::from_toml(include_str!("../config.example.toml")).unwrap();
        let default = Config::default();
        example.validate().unwrap();
        assert_eq!(example.output, default.output);
        assert_eq!(example.domain, default.domain);
        assert_eq!(example.limit, default.limit);
        assert_eq!(example.max_pages, default.max_pages);
        assert_eq!(example.max_image_mib, default.max_image_mib);
        assert_eq!(example.timeout_secs, default.timeout_secs);
        assert_eq!(example.request_delay_ms, default.request_delay_ms);
        assert_eq!(example.offline, default.offline);
        assert!(example.search.params().next().is_none());
        assert!(example.files.allowed_formats.is_empty());
        assert!(example.files.allowed_types.is_empty());
        assert!(example.evaluation.is_none());
        assert!(matches!(example.nonconforming, Rejection::Review));
        assert!(matches!(example.evaluation_rejected, Rejection::Review));
        assert!(matches!(example.evaluation_failed, Rejection::Review));
    }
}
