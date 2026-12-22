# Getting started

`yandex` is an independent Rust command-line tool and library that archives
Yandex Images results on your own disk. It saves original files and a JSON
index, and can build an offline gallery to browse them. A normal run needs no
account, browser automation, server, or AI provider.

::: warning Not affiliated with Yandex
This project is not affiliated with or endorsed by Yandex LLC. Content belongs
to its respective owners. Archive only material you are allowed to access, and
respect Yandex’s Terms of Use and rate limits.
:::

## Install

Install with Cargo, using Rust 1.89 or newer:

```sh
cargo install yandex
```

::: details No Rust? Use Docker
```sh
docker run --rm -p 127.0.0.1:8787:8787 -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex
```

This runs the [local server](./server) at <http://localhost:8787/>. See
[Docker](./docker).
:::

## Save your first archive

```sh
yandex "Macro photography nature" --limit 25 --output nature --offline --progress
```

| Part | Meaning |
| --- | --- |
| `"Macro photography nature"` | What to search for. Quote it so it stays one argument. |
| `--limit 25` | Try at most 25 new originals. |
| `--output nature` | Save everything in the `nature` folder. |
| `--offline` | Build the gallery. |
| `--progress` | Show what happens while it runs. |

This creates the `nature` folder:

```text
nature/
├── index.html    the gallery: open this
├── index.json    every original: source, URL, size, format, decision
├── images/       originals that were kept
└── review/       originals that need a look
```

Open `nature/index.html` in a browser to see the [offline gallery](./gallery).
Files land in `review/` when they do not fit your rules; see
[Configuration](./configuration).

::: tip `--offline` is about the gallery
It creates a gallery that works offline. It does **not** turn off the network
while archiving.
:::

## What happens during a run

![Read results, get each original, check it, then store it in images, in review, or only in the index. The index and gallery are saved after every image.](/diagrams/pipeline.svg)

## Read the result

With `--progress`, a status line on stderr shows the current page, how many
originals were tried, and what happened to them. When the run ends, a terminal
gets a short summary:

![Animation: one command reads two results pages, saves 56 originals, and prints a summary with a link to the gallery](/diagrams/terminal.svg)

When stdout is redirected, or with `--json`, the same report is printed as
JSON. See [Command line](../reference/cli#report) for its fields.

## Prefer the browser?

Serve a folder and create galleries from a search box instead:

```sh
yandex --serve --output galleries   # then open http://localhost:8787/
```

Or run the same server with [Docker](./docker), without installing Rust.

## Next steps

| I want to… | Read |
| --- | --- |
| Archive a URL instead of a query | [Choose an input](./inputs) |
| Raise the limits, resume, or stop early | [Runs, limits, and resuming](./runs) |
| Explore the results | [Offline gallery](./gallery) and [Similar images](./similar-images) |
| Create and curate galleries from the browser | [Local server](./server) |
