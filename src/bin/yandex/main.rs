//! Command-line interface for archiving Yandex Images results.

mod challenge;
mod terminal;

use std::{
    fs,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

use anyhow::{Context, Result};
use clap::{Parser, ValueEnum, builder::PossibleValuesParser};
use yandex::{Challenge, Config, Interrupt, Progress, Rejection, SUPPORTED_DOMAINS, Stop};

use crate::{
    challenge::{PROMPTING, archive_interactive},
    terminal::{CLEAR_LINE, ProgressView, Style, SummaryContext, summary},
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum OnChallenge {
    /// Prompt in a terminal; otherwise stop without waiting.
    Auto,
    /// Require a terminal and prompt when challenged.
    Prompt,
    /// Always stop without prompting.
    Stop,
}

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// Text query or a Yandex Images search, viewer, or similar-results URL.
    #[arg(required_unless_present_any = ["render_existing", "similar_to", "similar_to_file", "serve"])]
    input: Option<String>,
    /// Read an explicit TOML configuration file.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Archive directory (default: yandex-archive).
    #[arg(short, long)]
    output: Option<PathBuf>,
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
    progress: bool,
    /// Print the final report as JSON, even in a terminal (the default when stdout is redirected).
    #[arg(long)]
    json: bool,
    /// Generate a local HTML gallery, with no network dependencies.
    #[arg(long, conflicts_with = "no_offline")]
    offline: bool,
    /// Override offline = true from a TOML configuration.
    #[arg(long)]
    no_offline: bool,
    /// Serve a folder of galleries in the browser: create, browse, move, delete, find similar.
    #[arg(long, conflicts_with_all = ["input", "similar_to", "similar_to_file", "render_existing", "from_html"])]
    serve: bool,
    /// Address for --serve to listen on (default: 127.0.0.1; use 0.0.0.0 in a container).
    #[arg(long, value_name = "IP")]
    bind: Option<std::net::IpAddr>,
    /// Port for --serve (default: 8787; 0 picks a free port).
    #[arg(long)]
    port: Option<u16>,
    /// Regenerate an existing gallery from its JSON index, without using the network.
    #[arg(long, conflicts_with_all = ["input", "no_offline", "similar_to", "similar_to_file"])]
    render_existing: bool,
    /// Import one results page saved as HTML in your browser; INPUT is its final URL.
    #[arg(
        long,
        value_name = "FILE",
        conflicts_with = "render_existing",
        requires = "input"
    )]
    from_html: Option<PathBuf>,
    /// Archive related images for a local image ID; optionally supply Yandex's similar-results URL.
    #[arg(long, value_name = "IMAGE_ID")]
    similar_to: Option<String>,
    /// Find images similar to a picture on your computer; it is added to --output.
    #[arg(long, value_name = "FILE", conflicts_with_all = ["input", "similar_to", "from_html"])]
    similar_to_file: Option<PathBuf>,
    /// How to handle verification during HTTP archiving.
    #[arg(long, value_enum, default_value = "auto")]
    on_challenge: OnChallenge,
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

fn load_config(cli: &mut Cli) -> Result<Config> {
    let mut config = if let Some(path) = &cli.config {
        let text = fs::read_to_string(path)
            .with_context(|| format!("read configuration {}", path.display()))?;
        Config::from_toml(&text).with_context(|| format!("parse {}", path.display()))?
    } else {
        Config::default()
    };
    if let Some(output) = cli.output.take() {
        config.output = output;
    }
    if let Some(domain) = cli.domain.take() {
        config.domain = domain;
    }
    if let Some(limit) = cli.limit {
        config.limit = limit;
    }
    if let Some(max_pages) = cli.max_pages {
        config.max_pages = max_pages;
    }
    if cli.offline || cli.no_offline {
        config.offline = cli.offline;
    }
    if let Some(policy) = cli.nonconforming {
        config.nonconforming = policy;
    }
    if cli.no_evaluation {
        config.evaluation = None;
    }
    for (target, value) in [
        (&mut config.search.orientation, cli.orientation.take()),
        (&mut config.search.kind, cli.kind.take()),
        (&mut config.search.color, cli.color.take()),
        (&mut config.search.size, cli.size.take()),
        (&mut config.search.format, cli.format.take()),
    ] {
        if value.is_some() {
            *target = value;
        }
    }
    Ok(config)
}

const DEFAULT_PORT: u16 = 8787;

/// The first Ctrl+C asks the run to stop after the current request, which
/// keeps the index and gallery complete. A second one, or one at the
/// verification prompt, exits at once; checkpoints are already on disk.
fn handle_ctrl_c(interrupt: Interrupt) {
    static PRESSES: AtomicUsize = AtomicUsize::new(0);
    let clear = if io::stderr().is_terminal() {
        CLEAR_LINE
    } else {
        ""
    };
    let installed = ctrlc::set_handler(move || {
        if PROMPTING.load(Ordering::SeqCst) || PRESSES.fetch_add(1, Ordering::SeqCst) > 0 {
            eprintln!("{clear}yandex: stopped. Completed work is saved.");
            std::process::exit(130);
        }
        interrupt.trigger();
        eprintln!(
            "{clear}yandex: stopping after the current request and saving the gallery… \
             (press Ctrl+C again to quit now)"
        );
    });
    if let Err(error) = installed {
        eprintln!("yandex: Ctrl+C will stop without a final gallery refresh: {error}");
    }
}

// clap counts a boolean flag as always present, so `requires = "serve"` cannot express this.
fn check_flags(cli: &Cli) -> Result<()> {
    anyhow::ensure!(cli.serve || cli.port.is_none(), "--port requires --serve");
    anyhow::ensure!(cli.serve || cli.bind.is_none(), "--bind requires --serve");
    Ok(())
}

fn run(mut cli: Cli) -> Result<ExitCode> {
    check_flags(&cli)?;
    let config = load_config(&mut cli)?;
    if cli.render_existing {
        yandex::generate_offline(&config.output)?;
        if io::stdout().is_terminal() && !cli.json {
            println!(
                "Gallery rebuilt: {}",
                config.output.join("index.html").display()
            );
        }
        return Ok(ExitCode::SUCCESS);
    }
    if cli.serve {
        // Every change is already on disk, so Ctrl+C or `docker stop` can exit at once.
        let _ = ctrlc::set_handler(|| {
            eprintln!("\nyandex: server stopped");
            std::process::exit(0);
        });
        let bind = std::net::SocketAddr::new(
            cli.bind.unwrap_or(std::net::Ipv4Addr::LOCALHOST.into()),
            cli.port.unwrap_or(DEFAULT_PORT),
        );
        yandex::serve(&config, bind, |url| {
            eprintln!(
                "yandex: serving the galleries in {} at {url}",
                config.output.display()
            );
            eprintln!(
                "yandex: open it in a browser to create, browse, and curate galleries; press Ctrl+C to stop"
            );
        })?;
        return Ok(ExitCode::SUCCESS);
    }
    handle_ctrl_c(config.interrupt.clone());
    let operation = Operation {
        input: cli.input.as_deref(),
        seed: cli.similar_to.as_deref(),
        file: cli.similar_to_file.as_deref(),
    };
    let mut view = cli.progress.then(ProgressView::new);
    let progress = |event: Progress| {
        if let Some(view) = view.as_mut() {
            view.event(event);
        }
    };
    let result = if let Some(html) = cli.from_html.clone() {
        let url = operation
            .input
            .context("expected the browser's results URL")?;
        operation.import(url, html, &config, progress)
    } else {
        let terminal = io::stdin().is_terminal() && io::stderr().is_terminal();
        let prompt = match cli.on_challenge {
            OnChallenge::Auto => terminal,
            OnChallenge::Prompt => {
                anyhow::ensure!(
                    terminal,
                    "--on-challenge prompt requires terminal input and stderr"
                );
                true
            }
            OnChallenge::Stop => false,
        };
        if prompt {
            archive_interactive(operation, &config, progress)
        } else {
            operation.online(&config, progress, |_| false)
        }
    };
    if let Some(view) = view.as_mut() {
        view.clear();
    }
    let report = result?;
    if let Some(next) = &report.next_page {
        eprintln!("yandex: next results page to open and save in your browser:\n  {next}");
    }
    if cli.json || !io::stdout().is_terminal() {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        let context = SummaryContext {
            limit: config.limit,
            output: &config.output,
            offline: config.offline,
        };
        print!("{}", summary(&report, &context, Style::for_stream(true)));
    }
    Ok(if report.stop == Stop::Interrupted {
        ExitCode::from(130)
    } else {
        ExitCode::SUCCESS
    })
}

#[derive(Clone, Copy)]
pub(crate) struct Operation<'a> {
    input: Option<&'a str>,
    seed: Option<&'a str>,
    file: Option<&'a std::path::Path>,
}

impl Operation<'_> {
    pub(crate) fn online(
        self,
        config: &Config,
        progress: impl FnMut(Progress),
        retry: impl FnMut(&Challenge) -> bool,
    ) -> Result<yandex::Report> {
        if let Some(file) = self.file {
            // Show the ID before searching: a saved results page for this
            // picture is imported with `--similar-to <ID> --from-html`.
            let id = yandex::import_picture(file, config)?;
            eprintln!("yandex: the picture is image {id}");
            yandex::archive_similar(&id, None, config, progress, retry)
        } else if let Some(seed) = self.seed {
            yandex::archive_similar(seed, self.input, config, progress, retry)
        } else {
            yandex::archive_with_challenge_retry(
                self.input
                    .context("expected a text query or Yandex Images URL")?,
                config,
                progress,
                retry,
            )
        }
    }

    pub(crate) fn import(
        self,
        url: &str,
        html: PathBuf,
        config: &Config,
        progress: impl FnMut(Progress),
    ) -> Result<yandex::Report> {
        if let Some(file) = self.file {
            // Already stored by the online run; this only looks up its ID.
            let id = yandex::import_picture(file, config)?;
            yandex::archive_saved_similar_page(&id, url, html, config, progress)
        } else if let Some(seed) = self.seed {
            yandex::archive_saved_similar_page(seed, url, html, config, progress)
        } else {
            yandex::archive_saved_page(url, html, config, progress)
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("yandex: {error:#}");
            if error
                .downcast_ref::<Challenge>()
                .is_some_and(|challenge| challenge.can_import_results)
            {
                eprintln!(
                    "In the browser, use Save Page As (HTML only) on the results, then run:\n  \
                     yandex '<results URL from the browser>' --from-html results.html --progress --offline\n\
                     Keep the same --output and --config options, if you used them. For similar\n\
                     images, add --similar-to with the image ID (for a picture from your\n\
                     computer, the ID printed when it was added)."
                );
            }
            ExitCode::FAILURE
        }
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
        assert!(check_flags(&port_only).is_err());
        let bind_only = Cli::try_parse_from(["yandex", "query", "--bind", "0.0.0.0"]).unwrap();
        assert!(check_flags(&bind_only).is_err());
        let served =
            Cli::try_parse_from(["yandex", "--serve", "--port", "0", "--bind", "0.0.0.0"]).unwrap();
        assert!(check_flags(&served).is_ok());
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
