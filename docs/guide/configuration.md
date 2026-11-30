# Configuration

Settings come from three places, in this order of precedence:

**command-line flags > an explicit `--config` file > built-in defaults**

No TOML or `.env` file is loaded automatically.

## Use a settings file

Copy the [example configuration](https://github.com/yandex-rs/yandex/blob/main/config.example.toml)
and edit it. It starts with the built-in defaults, with remote evaluation off.

```sh
cp config.example.toml settings.toml
yandex "Macro photography nature" --config settings.toml --output nature --offline
```

Use `--no-offline` or `--no-evaluation` to override those settings from TOML
for one run.

## What you can set

| Setting | What it controls |
| --- | --- |
| `output` / `--output` | The archive folder (default `yandex-archive`). |
| `domain` / `--domain` | The site for a text query or generated similar search. Pasted URLs use their own host. |
| `[search]` / search flags | Hints sent to Yandex: `orientation`, `kind`, `color`, `size`, `format`. Explicit hints override matching parameters in text-search URLs; viewer and similar-results links are not rewritten. |
| `[files]` | Local rules checked against the decoded original: inclusive width and height bounds, allowed formats, and `still` or `animated` type. Empty lists impose no restriction. |
| `nonconforming` / `--nonconforming` | What happens to a valid image that fails `[files]`: keep it under `review/` (default) or record `"discard"` without the file. |
| `offline` / `--offline` | Build the offline gallery. |
| `[evaluation]` | Optional [model evaluation](./evaluation). |
| Limits | See [Runs, limits, and resuming](./runs#limits). |

Search filters are hints, not guarantees about the files you get. Local file
types are `still` and `animated`, not content categories like `photo`.
