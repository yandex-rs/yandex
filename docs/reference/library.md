# Rust library

The crate is also a library. Add it with `cargo add yandex`.

```rust
use yandex::{archive, Config};

fn main() -> anyhow::Result<()> {
    let config = Config::from_toml("limit = 25\noffline = true")?;
    let report = archive("Macro photography nature", &config)?;
    println!("Saved {}; queued for review: {}", report.saved, report.review);
    Ok(())
}
```

All operations are blocking; run them off async executor threads. Files and
index checkpoints stay on disk if a run stops.

## Functions

| Function | Purpose |
| --- | --- |
| `archive(input, &config)` | Archive a query or URL. |
| `archive_with_progress(input, &config, progress)` | Same, with synchronous `Progress` callbacks. |
| `archive_with_challenge_retry(input, &config, progress, retry)` | Same, with a callback that decides whether to retry a verification challenge. |
| `archive_similar(image_id, url, &config, progress, retry)` | Archive images similar to an archived image: the image viewer’s related images first, then reverse image search. |
| `archive_similar_to_file(path, &config, progress, retry)` | Add a local picture to the archive and archive images similar to it; returns its image ID with the report. |
| `import_picture(path, &config)` | Add a local picture to the archive without searching; returns its image ID. Repeating it returns the same ID. |
| `archive_saved_page(url, html, &config, progress)` | Import a browser-saved results page. |
| `archive_saved_similar_page(image_id, url, html, &config, progress)` | Import saved similar results for an archived image. |
| `generate_offline(dir)` | Rebuild `index.html` from `index.json`. |
| `serve(&config, bind, ready)` | Run the [local server](../guide/server) for the galleries in `config.output`. |

## Stop a run

`Config::interrupt` is an `Interrupt`: a cloneable flag. Clone it before
starting and call `trigger()` from another thread or a signal handler. The run
stops after the current request and returns a `Report` with
`Stop::Interrupted`.

```rust
let config = yandex::Config::default();
let stop = config.interrupt.clone();
ctrlc::set_handler(move || stop.trigger())?;
let report = yandex::archive("Macro photography nature", &config)?;
```

## Types

| Type | Purpose |
| --- | --- |
| `Config` | All settings; `Config::from_toml` parses a settings file. |
| `Report`, `Stop` | The result of a run and why it ended. |
| `Progress`, `Outcome` | Progress events and the outcome of each original. |
| `Challenge` | The error for a verification challenge; downcast to read its URL. |
| `Interrupt` | A shared flag that stops a run at the next safe point. |
| `FileRules`, `SearchFilters`, `Rejection` | Parts of `Config`. |
| `SUPPORTED_DOMAINS` | The sites `--domain` accepts. |

See [docs.rs/yandex](https://docs.rs/yandex) for the full API.
