# Rust library

The crate is also a library. Add it with `cargo add yandex`.

```rust
use yandex::{archive, Config};

fn main() -> anyhow::Result<()> {
    let config = Config::from_toml("limit = 25\noffline = true")?;
    let report = archive("Macro photography nature", &config, &mut ())?;
    println!("Saved {}; queued for review: {}", report.saved, report.review);
    Ok(())
}
```

All operations are blocking; run them off async executor threads. Files and
index checkpoints stay on disk if a run stops.

```text
 Config ──────┐             ┌──► archive folder on disk
              ▼             │
 input ──► archive(…) ──────┼──► Report: counts, stop reason
              ▲ │           │
    continue? │ │ progress, └──► or an error, like Challenge
              │ ▼ challenge
            Observer
```

## Functions

| Function | Purpose |
| --- | --- |
| `archive(input, &config, &mut observer)` | Archive a query or URL. |
| `archive_similar(image_id, url, &config, &mut observer)` | Archive images similar to an archived image: the image viewer’s related images first, then reverse image search. |
| `import_picture(path, &config)` | Add a local picture to the archive without searching; returns its image ID, for `archive_similar`. Repeating it returns the same ID. |
| `archive_saved_page(url, html, similar_to, &config, &mut observer)` | Import a browser-saved results page. With the ID of an archived image in `similar_to`, import saved similar results for it. |
| `generate_offline(dir)` | Rebuild `index.html` from `index.json`. |
| `serve(&config, bind, ready)` | Run the [local server](../guide/server) for the galleries in `config.output`. |

## Follow a run

The last argument is an `Observer`. Pass `&mut ()` to ignore progress and stop
at a verification challenge, or implement the trait. Both methods are optional:

```rust
use yandex::{Challenge, Observer, Progress};

struct Console;

impl Observer for Console {
    fn progress(&mut self, event: Progress) {
        eprintln!("{event:?}");
    }

    fn retry_challenge(&mut self, challenge: &Challenge) -> bool {
        eprintln!("Solve the CAPTCHA at {}, then press Enter", challenge.url);
        std::io::stdin().read_line(&mut String::new()).is_ok()
    }
}
```

Return `true` from `retry_challenge` to repeat the blocked request with the
same HTTP client. A request is repeated at most three times.

## Stop a run

`Config::interrupt` is an `Interrupt`: a cloneable flag. Clone it before
starting and call `trigger()` from another thread or a signal handler. The run
stops after the current request and returns a `Report` with
`Stop::Interrupted`.

```rust
let config = yandex::Config::default();
let stop = config.interrupt.clone();
ctrlc::set_handler(move || stop.trigger())?;
let report = yandex::archive("Macro photography nature", &config, &mut ())?;
```

## Types

| Type | Purpose |
| --- | --- |
| `Config` | All settings; `Config::from_toml` parses a settings file. |
| `Report`, `Stop` | The result of a run and why it ended. |
| `Observer` | Receives progress and decides whether to retry a challenge. |
| `Progress`, `Outcome` | Progress events and the outcome of each original. |
| `Challenge` | The error for a verification challenge; downcast to read its URL. |
| `Interrupt` | A shared flag that stops a run at the next safe point. |
| `FileRules`, `SearchFilters`, `Rejection` | Parts of `Config`. |
| `SUPPORTED_DOMAINS` | The sites `--domain` accepts. |

See [docs.rs/yandex](https://docs.rs/yandex) for the full API.
