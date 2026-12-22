//! Command-line interface for archiving Yandex Images results.

mod challenge;
mod cli;
mod operation;
mod terminal;

use std::{
    io::{self, IsTerminal},
    net::{Ipv4Addr, SocketAddr},
    process::ExitCode,
    sync::atomic::{AtomicUsize, Ordering},
};

use anyhow::{Context, Result, ensure};
use clap::Parser;
use yandex::{Challenge, Config, Interrupt, Report, Stop};

use crate::{
    challenge::{Console, PROMPTING},
    cli::{Cli, OnChallenge},
    operation::{Operation, SavedPage},
    terminal::{CLEAR_LINE, ProgressView, Style, SummaryContext, summary},
};

const DEFAULT_PORT: u16 = 8787;
/// The conventional exit status after Ctrl+C.
const INTERRUPTED: u8 = 130;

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
            std::process::exit(INTERRUPTED.into());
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

fn run(cli: &Cli) -> Result<ExitCode> {
    cli.check()?;
    let config = cli.config()?;
    if cli.render_existing {
        rebuild_gallery(cli, &config)?;
        return Ok(ExitCode::SUCCESS);
    }
    if cli.serve {
        serve(cli, &config)?;
        return Ok(ExitCode::SUCCESS);
    }
    handle_ctrl_c(config.interrupt.clone());
    let report = archive(cli, &config)?;
    print_report(cli, &config, &report)?;
    Ok(if report.stop == Stop::Interrupted {
        ExitCode::from(INTERRUPTED)
    } else {
        ExitCode::SUCCESS
    })
}

fn rebuild_gallery(cli: &Cli, config: &Config) -> Result<()> {
    yandex::generate_offline(&config.output)?;
    if io::stdout().is_terminal() && !cli.json {
        println!(
            "Gallery rebuilt: {}",
            config.output.join("index.html").display()
        );
    }
    Ok(())
}

fn serve(cli: &Cli, config: &Config) -> Result<()> {
    // Every change is already on disk, so Ctrl+C or `docker stop` can exit at once.
    let _ = ctrlc::set_handler(|| {
        eprintln!("\nyandex: server stopped");
        std::process::exit(0);
    });
    let bind = SocketAddr::new(
        cli.bind.unwrap_or(Ipv4Addr::LOCALHOST.into()),
        cli.port.unwrap_or(DEFAULT_PORT),
    );
    yandex::serve(config, bind, |url| {
        eprintln!(
            "yandex: serving the galleries in {} at {url}",
            config.output.display()
        );
        eprintln!(
            "yandex: open it in a browser to create, browse, and curate galleries; press Ctrl+C to stop"
        );
    })
}

fn archive(cli: &Cli, config: &Config) -> Result<Report> {
    let operation = Operation::from_cli(cli)?;
    let view = cli.progress.then(ProgressView::new);
    if let Some(html) = &cli.from_html {
        let page = SavedPage {
            url: cli
                .input
                .clone()
                .context("expected the browser's results URL")?,
            html: html.clone(),
        };
        return operation.import(&page, config, &mut Console::new(view, false));
    }
    let terminal = io::stdin().is_terminal() && io::stderr().is_terminal();
    let prompt = match cli.on_challenge {
        OnChallenge::Auto => terminal,
        OnChallenge::Prompt => {
            ensure!(
                terminal,
                "--on-challenge prompt requires terminal input and stderr"
            );
            true
        }
        OnChallenge::Stop => false,
    };
    Console::new(view, prompt).archive(operation, config)
}

fn print_report(cli: &Cli, config: &Config, report: &Report) -> Result<()> {
    if let Some(next) = &report.next_page {
        eprintln!("yandex: next results page to open and save in your browser:\n  {next}");
    }
    if cli.json || !io::stdout().is_terminal() {
        println!("{}", serde_json::to_string_pretty(report)?);
    } else {
        let context = SummaryContext {
            limit: config.limit,
            output: &config.output,
            offline: config.offline,
        };
        print!("{}", summary(report, &context, Style::for_stream(true)));
    }
    Ok(())
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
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
