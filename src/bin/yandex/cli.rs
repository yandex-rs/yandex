//! Command-line flags and how they override the settings file.

use std::{fs, net::IpAddr, path::PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum, builder::PossibleValuesParser};
use yandex::{Config, Rejection, SUPPORTED_DOMAINS};

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum OnChallenge {
    /// Prompt in a terminal; otherwise stop without waiting.
    Auto,
    /// Require a terminal and prompt when challenged.
    Prompt,
    /// Always stop without prompting.
    Stop,
}

#[derive(Debug, Parser)]
#[command(version, about)]
pub(crate) struct Cli {
    /// Text query or a Yandex Images search, viewer, or similar-results URL.
    #[arg(required_unless_present_any = ["render_existing", "similar_to", "similar_to_file", "serve"])]
    pub(crate) input: Option<String>,
    /// Read an explicit TOML configuration file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Archive directory (default: yandex-archive).
    #[arg(short, long)]
    pub(crate) output: Option<PathBuf>,
    /// Yandex domain for text queries and generated similar searches.
    #[arg(long, value_parser = PossibleValuesParser::new(SUPPORTED_DOMAINS))]
    domain: Option<String>,
    /// Maximum number of distinct new original URLs attempted (default: 100).
    #[arg(short, long)]
    limit: Option<usize>,
    /// Maximum result pages loaded (default: 2).
    #[arg(long)]
    max_pages: Option<usize>,
    /// Show page and download progress on stderr.
    #[arg(long)]
    pub(crate) progress: bool,
    /// Print the final report as JSON, even in a terminal (the default when stdout is redirected).
    #[arg(long)]
    pub(crate) json: bool,
    /// Generate a local HTML gallery, with no network dependencies.
    #[arg(long, conflicts_with = "no_offline")]
    offline: bool,
    /// Override offline = true from a TOML configuration.
    #[arg(long)]
    no_offline: bool,
    /// Serve a folder of galleries in the browser: create, browse, move, delete, find similar.
    #[arg(long, conflicts_with_all = ["input", "similar_to", "similar_to_file", "render_existing", "from_html"])]
    pub(crate) serve: bool,
    /// Address for --serve to listen on (default: 127.0.0.1; use 0.0.0.0 in a container).
    #[arg(long, value_name = "IP")]
    pub(crate) bind: Option<IpAddr>,
    /// Port for --serve (default: 8787; 0 picks a free port).
    #[arg(long)]
    pub(crate) port: Option<u16>,
    /// Regenerate an existing gallery from its JSON index, without using the network.
    #[arg(long, conflicts_with_all = ["input", "no_offline", "similar_to", "similar_to_file"])]
    pub(crate) render_existing: bool,
    /// Import one results page saved as HTML in your browser; INPUT is its final URL.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with = "render_existing",
        requires = "input"
    )]
    pub(crate) from_html: Option<PathBuf>,
    /// Archive related images for a local image ID; optionally supply Yandex's similar-results URL.
    #[arg(long, value_name = "IMAGE_ID")]
    pub(crate) similar_to: Option<String>,
    /// Find images similar to a picture on your computer; it is added to --output.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["input", "similar_to", "from_html"])]
    pub(crate) similar_to_file: Option<PathBuf>,
    /// How to handle verification during HTTP archiving.
    #[arg(long, value_enum, default_value = "auto")]
    pub(crate) on_challenge: OnChallenge,
    /// Yandex search orientation (e.g. vertical).
    #[arg(long)]
    orientation: Option<String>,
    /// Yandex search image kind (e.g. photo).
    #[arg(long)]
    kind: Option<String>,
    /// Yandex search color (e.g. orange).
    #[arg(long)]
    color: Option<String>,
    /// Yandex search image size (e.g. large).
    #[arg(long)]
    size: Option<String>,
    /// Yandex search file format (e.g. png).
    #[arg(long)]
    format: Option<String>,
    /// Where locally nonconforming images go.
    #[arg(long, value_enum)]
    nonconforming: Option<Rejection>,
    /// Disable remote evaluation enabled in TOML.
    #[arg(long)]
    no_evaluation: bool,
}

impl Cli {
    /// clap counts a boolean flag as always present, so `requires = "serve"`
    /// cannot express this.
    pub(crate) fn check(&self) -> Result<()> {
        ensure!(self.serve || self.port.is_none(), "--port requires --serve");
        ensure!(self.serve || self.bind.is_none(), "--bind requires --serve");
        Ok(())
    }

    /// The settings file, if any, overridden by the flags.
    pub(crate) fn config(&self) -> Result<Config> {
        let mut config = if let Some(path) = &self.config {
            let text = fs::read_to_string(path)
                .with_context(|| format!("read configuration {}", path.display()))?;
            Config::from_toml(&text).with_context(|| format!("parse {}", path.display()))?
        } else {
            Config::default()
        };
        if let Some(output) = &self.output {
            config.output.clone_from(output);
        }
        if let Some(domain) = &self.domain {
            config.domain.clone_from(domain);
        }
        if let Some(limit) = self.limit {
            config.limit = limit;
        }
        if let Some(max_pages) = self.max_pages {
            config.max_pages = max_pages;
        }
        if self.offline || self.no_offline {
            config.offline = self.offline;
        }
        if let Some(policy) = self.nonconforming {
            config.nonconforming = policy;
        }
        if self.no_evaluation {
            config.evaluation = None;
        }
        for (target, value) in [
            (&mut config.search.orientation, &self.orientation),
            (&mut config.search.kind, &self.kind),
            (&mut config.search.color, &self.color),
            (&mut config.search.size, &self.size),
            (&mut config.search.format, &self.format),
        ] {
            if value.is_some() {
                target.clone_from(value);
            }
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_needs_no_input_and_rejects_archive_inputs() {
        let args = Cli::try_parse_from(["yandex", "--serve", "--output", "a"]).unwrap();
        assert!(args.serve && args.input.is_none());
        assert_eq!(args.port, None);
        assert!(Cli::try_parse_from(["yandex", "--serve", "query"]).is_err());
        let port_only = Cli::try_parse_from(["yandex", "query", "--port", "1"]).unwrap();
        assert!(port_only.check().is_err());
        let bind_only = Cli::try_parse_from(["yandex", "query", "--bind", "0.0.0.0"]).unwrap();
        assert!(bind_only.check().is_err());
        let served =
            Cli::try_parse_from(["yandex", "--serve", "--port", "0", "--bind", "0.0.0.0"]).unwrap();
        assert!(served.check().is_ok());
    }

    #[test]
    fn similar_to_file_needs_no_query_and_excludes_other_inputs() {
        let args =
            Cli::try_parse_from(["yandex", "--similar-to-file", "fox.jpg", "-o", "a"]).unwrap();
        assert_eq!(
            args.similar_to_file.as_deref(),
            Some(std::path::Path::new("fox.jpg"))
        );
        assert!(Cli::try_parse_from(["yandex", "--similar-to-file", "a.jpg", "query"]).is_err());
        assert!(Cli::try_parse_from(["yandex", "--similar-to-file", "a.jpg", "--serve"]).is_err());
    }

    #[test]
    fn similar_command_needs_no_positional_query_but_import_needs_results_url() {
        let args =
            Cli::try_parse_from(["yandex", "--similar-to", "test", "--output", "."]).unwrap();
        assert_eq!(args.similar_to.as_deref(), Some("test"));
        assert!(args.input.is_none());
        assert!(
            Cli::try_parse_from(["yandex", "--similar-to", "test", "--from-html", "test.html"])
                .is_err()
        );
    }
}
