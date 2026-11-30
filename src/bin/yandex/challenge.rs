//! Interactive handling of Yandex verification challenges.

use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::Result;
use yandex::{Challenge, Config, Progress};

use crate::Operation;

/// Set while the CLI waits for a verification choice, so Ctrl+C exits at once.
pub(crate) static PROMPTING: AtomicBool = AtomicBool::new(false);

pub(crate) enum PromptDecision {
    Retry,
    Import { url: String, html: PathBuf },
    Stop,
}

pub(crate) fn archive_interactive(
    operation: Operation<'_>,
    config: &Config,
    mut progress: impl FnMut(Progress),
) -> Result<yandex::Report> {
    let mut pending = None;
    let result = operation.online(config, &mut progress, |challenge| {
        PROMPTING.store(true, Ordering::SeqCst);
        let choice = prompt_challenge(challenge, &mut io::stdin().lock(), &mut io::stderr().lock());
        PROMPTING.store(false, Ordering::SeqCst);
        match choice {
            Ok(PromptDecision::Retry) => true,
            Ok(PromptDecision::Import { url, html }) => {
                pending = Some((url, html));
                false
            }
            Ok(PromptDecision::Stop) => false,
            Err(error) => {
                eprintln!("yandex: unable to read verification choice: {error}");
                false
            }
        }
    });
    match (result, pending) {
        // A bare challenge means the HTTP run finalized successfully and released
        // the archive lock. Do not hide an archive finalization error by importing.
        (Err(error), Some((url, html)))
            if error.is::<Challenge>() && error.chain().count() == 1 =>
        {
            eprintln!("yandex: switching to saved results in the same archive");
            operation.import(&url, html, config, progress)
        }
        (result, _) => result,
    }
}

fn prompt_challenge(
    challenge: &Challenge,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<PromptDecision> {
    writeln!(output, "\nyandex: {challenge}")?;
    writeln!(
        output,
        "Complete verification in your browser. There is no verification code to paste here."
    )?;
    loop {
        writeln!(output, "  [r] Retry the blocked request (Enter)")?;
        if challenge.can_import_results {
            writeln!(output, "  [i] Import a results page saved in the browser")?;
        }
        writeln!(output, "  [q] Stop and keep the archive")?;
        match ask(input, output, "Choose: ")?.as_deref() {
            Some("" | "r" | "R") => return Ok(PromptDecision::Retry),
            Some("q" | "Q") | None => return Ok(PromptDecision::Stop),
            Some("i" | "I") if challenge.can_import_results => {
                writeln!(
                    output,
                    "In your browser, save the verified results using Save Page As → HTML only."
                )?;
                let Some(url) = ask(input, output, "Results URL (not the CAPTCHA URL): ")? else {
                    return Ok(PromptDecision::Stop);
                };
                let Some(html) = ask(input, output, "Path to the saved HTML file: ")? else {
                    return Ok(PromptDecision::Stop);
                };
                if !url.is_empty() && !html.is_empty() {
                    return Ok(PromptDecision::Import {
                        url,
                        html: html.into(),
                    });
                }
                writeln!(output, "Both the results URL and HTML path are required.")?;
            }
            _ => writeln!(output, "Choose one of the options above.")?,
        }
    }
}

fn ask(
    input: &mut impl BufRead,
    output: &mut impl Write,
    label: &str,
) -> io::Result<Option<String>> {
    write!(output, "{label}")?;
    output.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn challenge(can_import_results: bool) -> Challenge {
        Challenge {
            url: "https://yandex.kz/showcaptcha?state=fixture"
                .parse()
                .unwrap(),
            can_import_results,
        }
    }

    #[test]
    fn pressing_enter_retries_but_eof_exits() {
        let mut output = Vec::new();
        assert!(matches!(
            prompt_challenge(&challenge(true), &mut &b"\n"[..], &mut output).unwrap(),
            PromptDecision::Retry
        ));
        assert!(matches!(
            prompt_challenge(&challenge(true), &mut &b""[..], &mut output).unwrap(),
            PromptDecision::Stop
        ));
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("showcaptcha?state=fixture")
        );
    }

    #[test]
    fn prompt_accepts_a_browser_results_url_and_file_path_with_spaces() {
        let input =
            b"i\nhttps://yandex.kz/images/search?text=fixture&p=2\nfolder/My Results.html\n";
        let choice = prompt_challenge(&challenge(true), &mut &input[..], &mut Vec::new()).unwrap();
        let PromptDecision::Import { url, html } = choice else {
            panic!("expected import")
        };
        assert!(url.ends_with("&p=2"));
        assert_eq!(html, PathBuf::from("folder/My Results.html"));
    }

    #[test]
    fn file_import_is_not_offered_for_original_downloads() {
        let mut output = Vec::new();
        let choice = prompt_challenge(&challenge(false), &mut &b"i\nq\n"[..], &mut output).unwrap();
        assert!(matches!(choice, PromptDecision::Stop));
        assert!(!String::from_utf8(output).unwrap().contains("[i]"));
    }
}
