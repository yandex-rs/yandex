<p align="center"><img src="docs/public/logo.svg" width="96" height="96" alt="yandex logo"></p>

<h1 align="center">yandex</h1>

<p align="center">
  <strong>Archive Yandex Images results on your own disk and browse them in a fast offline gallery.</strong>
</p>

<p align="center">
  <a href="https://crates.io/crates/yandex"><img src="https://img.shields.io/crates/v/yandex?color=2563eb" alt="Version on crates.io"></a>
  <a href="https://docs.rs/yandex"><img src="https://img.shields.io/docsrs/yandex" alt="API documentation status"></a>
  <a href="https://github.com/yandex-rs/yandex/actions/workflows/ci.yml"><img src="https://github.com/yandex-rs/yandex/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/crates/l/yandex?color=555" alt="MIT license"></a>
</p>

<p align="center">
  <a href="https://yandex-rs.github.io/yandex/"><strong>Documentation</strong></a> ·
  <a href="https://yandex-rs.github.io/yandex/guide/getting-started">Getting started</a> ·
  <a href="https://yandex-rs.github.io/yandex/reference/cli">CLI reference</a> ·
  <a href="https://docs.rs/yandex">API docs</a>
</p>

<p align="center"><img src="docs/public/diagrams/terminal.svg" alt="Animation: one yandex command reads two results pages, saves 56 originals, and prints a summary with a link to the gallery"></p>

`yandex` is an independent Rust command-line tool and library. It saves the
**original files** of Yandex Images results with a JSON index, and builds a
self-contained gallery you can open from disk. A normal run needs no account,
browser automation, server, or AI provider.

> [!NOTE]
> This project is not affiliated with or endorsed by Yandex LLC. Content
> belongs to its respective owners. Archive only material you are allowed to
> access, and respect Yandex’s Terms of Use and rate limits.

## Quick start

```sh
cargo install yandex                                             # Rust 1.89 or newer
yandex "Macro photography nature" --output nature --offline --progress
open nature/index.html                                           # or double-click it
```

Pick the way that suits you:

| I want to… | Run |
| --- | --- |
| 🔎 Archive a search | `yandex "red fox" --output foxes --offline` |
| 🔗 Archive a results page I have open | `yandex '<Yandex Images URL>' --output foxes --offline` |
| 🖼️ Start from a picture on my computer | `yandex --similar-to-file fox.jpg --output foxes --offline` |
| 🌐 Do everything in the browser | `yandex --serve --output galleries` |
| 🐳 Do that without installing Rust | [`docker run …`](#docker) |

## What you get

![The offline gallery: a justified grid of archived images with filters, search, and sorting](docs/public/gallery.png)

| | |
| --- | --- |
| 🎯 **Originals, not previews** | Full-size files are downloaded and verified. A thumbnail is never saved in their place. |
| 📴 **Offline gallery** | One HTML file with a justified grid, filters, sorting, a full-screen viewer, and light, dark, and system themes. |
| 🧭 **Similar images** | Find similar images for any archived image or a picture of your own, then for *their* similar images. |
| 💾 **Safe to stop** | Every image is checkpointed. Press Ctrl+C, and rerun later to continue. |
| 🌐 **Runs in the browser** | `--serve` adds a home page to create, browse, and curate galleries. Searches queue and run one after another. |
| 🔒 **Private** | Reads no browser cookies and loads no remote resources. Model evaluation is strictly opt-in. |

## How it works

<p align="center"><img src="docs/public/diagrams/pipeline.svg" alt="Diagram: read results, get each original, check it, then store it in images, in review, or only in the index. The index and gallery are saved after every image."></p>

The result is a plain folder that you can move, back up, or open anywhere:

```text
nature/
├── index.html    the gallery: open this
├── index.json    every original: source, URL, size, format, decision
├── images/       originals that were kept
└── review/       originals that need a look
```

## Follow similar images

Press <kbd>↓</kbd> on an image to see its similar images, and again for theirs.

<p align="center"><img src="docs/public/diagrams/similar.svg" alt="Animation: choosing an image in the gallery opens a row of similar images, and choosing one of those opens another row"></p>

<details>
<summary><strong>See it in the real viewer</strong></summary>

![The full-screen viewer with a photo, its thumbnails, and a running search for similar images](docs/public/similar.png)

</details>

## Docker

A ~12 MB Alpine image runs the same server, for `linux/amd64` and
`linux/arm64`:

```sh
docker run --rm -p 127.0.0.1:8787:8787 -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex
```

```text
 your browser                 container              your disk
┌────────────────┐  :8787  ┌────────────────┐ /data ┌──────────────┐
│ localhost:8787 │ ──────► │ yandex --serve │ ────► │ ./galleries/ │
└────────────────┘         └────────────────┘       └──────────────┘
```

## Documentation

| | Topic | What it covers |
| --- | --- | --- |
| **Start** | [Getting started](https://yandex-rs.github.io/yandex/guide/getting-started) | Install, first archive, reading the result |
| | [Choose an input](https://yandex-rs.github.io/yandex/guide/inputs) | Queries, results URLs, viewer and similar-results URLs |
| | [Runs, limits, and resuming](https://yandex-rs.github.io/yandex/guide/runs) | Progress, Ctrl+C, limits, pagination |
| | [Configuration](https://yandex-rs.github.io/yandex/guide/configuration) | Settings files and file rules |
| **Browse** | [Offline gallery](https://yandex-rs.github.io/yandex/guide/gallery) | Grid, viewer, keyboard, themes |
| | [Similar images](https://yandex-rs.github.io/yandex/guide/similar-images) | Similar images, and search by image |
| | [Local server](https://yandex-rs.github.io/yandex/guide/server) | Create, move, delete, and search from the browser |
| | [Docker](https://yandex-rs.github.io/yandex/guide/docker) | The container image and its options |
| **More** | [Verification challenges](https://yandex-rs.github.io/yandex/guide/verification) | CAPTCHAs and importing saved pages |
| | [Model evaluation](https://yandex-rs.github.io/yandex/guide/evaluation) | Optional OpenRouter or OpenAI checks |
| **Reference** | [Command line](https://yandex-rs.github.io/yandex/reference/cli) | Every flag, the report, exit codes |
| | [Archive format](https://yandex-rs.github.io/yandex/reference/archive-format) | `index.json` and the folder layout |
| | [Rust library](https://yandex-rs.github.io/yandex/reference/library) | Using the crate from Rust |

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
