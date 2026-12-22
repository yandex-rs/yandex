# Docker

A small Alpine-based image runs the [local server](./server), so you can create
and browse galleries without installing Rust. It is published to GitHub
Packages for `linux/amd64` and `linux/arm64`.

```sh
docker run --rm -p 127.0.0.1:8787:8787 \
  -v "$PWD/galleries:/data" \
  ghcr.io/yandex-rs/yandex
```

```text
 your browser                 container              your disk
┌────────────────┐  :8787  ┌────────────────┐ /data ┌──────────────┐
│ localhost:8787 │ ──────► │ yandex --serve │ ────► │ ./galleries/ │
└────────────────┘         └────────────────┘       └──────────────┘
```

Open <http://localhost:8787/>. Galleries are stored in `./galleries` on your
machine, one folder each, and can also be opened from disk.

::: tip Keep it local
Publish the port on `127.0.0.1` as above. The server has no accounts: anyone
who can reach it can create, change, and delete galleries.
:::

## Details

| Setting | Value |
| --- | --- |
| Image | `ghcr.io/yandex-rs/yandex` — tags `latest`, versions such as `0.2.0`, and commit SHAs |
| Data | `/data`, owned by user `10001` |
| Port | `8787` |
| Default command | `--serve --bind 0.0.0.0 --output /data` |

The container stops cleanly on `docker stop` or Ctrl+C; every change is already
on disk.

If the mounted folder belongs to another user, run the container as yourself
so it can write there:

```sh
docker run --rm --user "$(id -u):$(id -g)" -p 127.0.0.1:8787:8787 \
  -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex
```

## Use your settings

Mount a settings file and pass the server options again:

```sh
docker run --rm -p 127.0.0.1:8787:8787 \
  -v "$PWD/galleries:/data" -v "$PWD/settings.toml:/settings.toml:ro" \
  ghcr.io/yandex-rs/yandex \
  --serve --bind 0.0.0.0 --output /data --config /settings.toml
```

For [model evaluation](./evaluation), pass the API key with `-e`, for example
`-e OPENROUTER_API_KEY`.

## Run a command-line archive

The image’s entry point is `yandex`, so any command works:

```sh
docker run --rm -v "$PWD/galleries:/data" ghcr.io/yandex-rs/yandex \
  "Macro photography nature" --output /data/nature --offline --progress
```

## Build it yourself

```sh
docker build -t yandex .
```

The build compiles a static musl binary in `rust:alpine` and copies it into
`alpine` with root certificates only.
