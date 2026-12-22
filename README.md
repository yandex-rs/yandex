<p align="center"><img src="docs/public/logo.svg" width="96" height="96" alt="yandex logo"></p>

<h1 align="center">yandex</h1>

<p align="center">
  Archive Yandex Images results on your own disk and browse them in a fast offline gallery.<br>
  <a href="https://yandex-rs.github.io/yandex/"><strong>Documentation</strong></a> ·
  <a href="https://yandex-rs.github.io/yandex/guide/getting-started">Getting started</a> ·
  <a href="https://yandex-rs.github.io/yandex/reference/cli">CLI reference</a> ·
  <a href="https://docs.rs/yandex">API docs</a>
</p>

![The offline gallery: a justified grid of archived images with filters, search, and sorting](docs/public/gallery.png)

`yandex` is an independent Rust command-line tool and library. It saves the
original files of Yandex Images results with a JSON index, and builds a
self-contained gallery you can open from disk. A normal run needs no account,
browser automation, server, or AI provider.

> [!NOTE]
> This project is not affiliated with or endorsed by Yandex LLC. Content
> belongs to its respective owners. Archive only material you are allowed to
> access, and respect Yandex’s Terms of Use and rate limits.

## Quick start

Install with Rust 1.89 or newer, archive a search, and open the gallery:

```sh
cargo install yandex
yandex "Macro photography nature" --output nature --offline --progress
open nature/index.html          # or double-click it
```

Start from a picture on your computer instead:

```sh
yandex --similar-to-file fox.jpg --output foxes --offline --progress
```

Or do it all in the browser: serve a folder, create galleries from a search box
or an uploaded picture, and curate them:

```sh
yandex --serve --output galleries   # http://localhost:8787/
```

### Docker

A ~12 MB Alpine image runs the same server, for `linux/amd64` and
`linux/arm64`:

```sh
docker run --rm -p 127.0.0.1:8787:8787 -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex
```

## Highlights

- **Originals, not previews.** Full-size files are downloaded and verified; a
  thumbnail is never saved in their place.
- **Offline gallery.** Justified grid, filters, sorting, a full-screen viewer
  that fits every screen, and light, dark, and system themes.
- **Similar images.** Find similar images for any archived image, or upload a
  picture of your own (choose, drop, or paste it with Ctrl+V), then press <kbd>↓</kbd> to explore them, and again for
  *their* similar images. Results come from the Yandex image viewer’s related
  images first, then from reverse image search.
- **Safe to stop.** Every image is checkpointed. Press Ctrl+C and the index and
  gallery are saved; rerun to continue.
- **Runs in the browser.** `--serve` (or the Docker image) adds a home page of
  galleries: create new ones from a search, move and delete images, and run
  similar-image searches whose results appear while they run. Start as many
  searches as you like: they queue and run one after another automatically.
- **Private.** Reads no browser cookies, loads no remote resources, and model
  evaluation is strictly opt-in.

![The viewer with similar images](docs/public/similar.png)

## Documentation

| Topic | Read |
| --- | --- |
| Install, first archive, reading the result | [Getting started](https://yandex-rs.github.io/yandex/guide/getting-started) |
| Queries, results URLs, viewer and similar-results URLs | [Choose an input](https://yandex-rs.github.io/yandex/guide/inputs) |
| Progress, Ctrl+C, limits, pagination, resuming | [Runs, limits, and resuming](https://yandex-rs.github.io/yandex/guide/runs) |
| Settings files and file rules | [Configuration](https://yandex-rs.github.io/yandex/guide/configuration) |
| Grid, viewer, keyboard, themes | [Offline gallery](https://yandex-rs.github.io/yandex/guide/gallery) |
| Similar images, and search by image | [Similar images](https://yandex-rs.github.io/yandex/guide/similar-images) |
| Create galleries, move, delete, and search from the browser | [Local server](https://yandex-rs.github.io/yandex/guide/server) |
| The container image and its options | [Docker](https://yandex-rs.github.io/yandex/guide/docker) |
| CAPTCHAs and importing saved pages | [Verification challenges](https://yandex-rs.github.io/yandex/guide/verification) |
| Optional OpenRouter or OpenAI checks | [Model evaluation](https://yandex-rs.github.io/yandex/guide/evaluation) |
| Every flag, the report, exit codes | [Command line](https://yandex-rs.github.io/yandex/reference/cli) |
| `index.json` and the folder layout | [Archive format](https://yandex-rs.github.io/yandex/reference/archive-format) |
| Using the crate from Rust | [Rust library](https://yandex-rs.github.io/yandex/reference/library) |

The documentation source is in [`docs/`](docs). To preview it locally:

```sh
cd docs && npm install && npm run dev
```

## Library

```rust,no_run
use yandex::{archive, Config};

fn main() -> anyhow::Result<()> {
    let config = Config::from_toml("limit = 25\noffline = true")?;
    let report = archive("Macro photography nature", &config, &mut ())?;
    println!("Saved {}; queued for review: {}", report.saved, report.review);
    Ok(())
}
```

## License

[MIT](LICENSE)
