# Runs, limits, and resuming

## Watch a run

`--progress` shows a live status line on stderr: the page, a progress bar
toward `--limit`, and counts of saved, reviewed, duplicate, and unavailable
originals. When stderr is not a terminal, each event is printed on its own
line instead.

With `--offline`, the gallery is rewritten after every saved image. Open
`index.html` while the run is going and refresh it to see new images; a small
**Archiving** indicator shows when the page was last updated.

## Stop early

| Press | What happens |
| --- | --- |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> | Finishes the current download, saves the index and gallery, prints the summary with `stop: "interrupted"`, and exits with status 130. |
| <kbd>Ctrl</kbd>+<kbd>C</kbd> again | Quits immediately. Completed images and the last checkpointed gallery are already on disk. |

Rerun the same command to continue.

## Limits

| Setting | Default | Allowed | What it counts |
| --- | ---: | ---: | --- |
| `limit` / `--limit` | 100 | 1–100,000 | New distinct original URLs attempted per run, including failed downloads, reviewed or discarded files, and content duplicates. Already indexed URLs and URLs already tried in the run do not count. |
| `max_pages` / `--max-pages` | 2 | 1–1,000 | Result-page loads per online run, not image downloads. |
| `max_image_mib` | 64 | 1–128 | Maximum bytes per original, in MiB. |
| `timeout_secs` | 30 | 1–300 | Timeout for a listing or original download, in seconds. |
| `request_delay_ms` | 500 | 0–60,000 | Minimum interval between HTTP request starts, in milliseconds. |

Downloads are sequential. Some bounds are fixed, and raising `max_image_mib`
does not raise them:

| Fixed bound | Value |
| --- | ---: |
| Listing body or saved HTML file | 16 MiB |
| Image side | 32,768 pixels |
| Image area | 128 Mi pixels (about 134 megapixels) |
| Animation frames | 256 |
| Animation canvas, all frames together | 64 Mi pixels |

Supported formats are JPEG, PNG/APNG, GIF, WebP, and BMP. Files are never
resized or re-encoded. Unavailable, invalid, unsupported, or oversized
originals are counted and skipped; a preview is **never** substituted.

## Pagination

Online runs follow recognized next links. For text and dedicated similar
searches without a next-link chain, the CLI can advance the URL’s page
parameter. Pagination stops at an ended chain, at an empty page or one that
only repeats earlier URLs (when there is no next link), or at a repeated page
URL.

Ordinary redirects are followed within the allowed sites for listings and over
HTTP(S) for originals. HTTP 429 from a listing or original stops the run; wait
for any `Retry-After` before running again.

## Resume and deduplicate

The index is checkpointed as the run proceeds. Rerun with the same `--output`
to keep completed entries and skip known URLs:

```text
 result URL
     │
     ▼
 URL in the index? ───── yes ───► skipped, no download
     │ no
     ▼
 download ───────────── failed ─► unavailable, retried next run
     │ ok
     ▼
 same bytes in index? ── yes ───► duplicate, only its URL is added
     │ no
     ▼
 file rules, optional evaluation
     │
     ▼
 images/, review/, or index only
```

SHA-256 also detects identical
bytes from different URLs; different encodings of the same image are not
deduplicated. Unavailable originals are retried on a later run.

Use a new output folder to apply changed file or evaluation rules to content
that is already indexed. Use one writer per archive, on a local filesystem that
supports hard links and advisory locks.
