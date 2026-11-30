# Local server

The offline gallery is read-only. To curate from the browser, serve the
archive locally:

```sh
yandex --serve --output nature            # http://127.0.0.1:8787/
yandex --serve --output nature --port 0   # any free port
```

Open the printed address. The viewer then offers more actions.

## Find similar images

Opens a small dialog for the number of result pages and the maximum number of
new images, then searches Yandex in the background, like
[`--similar-to`](./similar-images#from-the-command-line). The dialog remembers
your last values.

A progress card shows the current page, how many originals were checked, and
how many are new:

- New images are merged into the page as they arrive. **Show** opens the
  similar images found so far, and the list grows while you browse.
- **Stop** ends the search after the current download.
- If Yandex asks for verification, the card links to the verification page.

One search runs at a time. Searches use the settings from `--config` when you
pass it to `--serve` (domain, file rules, evaluation, request delay).

## Move or delete

- **Move to Review** / **Move to Kept** moves the file between `review/` and
  `images/`.
- **Delete** (or the <kbd>Delete</kbd> key) removes the file after you confirm.
  The image stays in `index.json` as discarded, so later runs do not download
  its URL again.

`index.html` on disk is updated too, so the offline copy stays current.

## Security

- The server listens on `127.0.0.1` only and rejects other `Host` names.
- It serves only the archive’s own files.
- Changes require a token that only the page it served receives. These buttons
  never appear when `index.html` is opened from disk.
- A change is refused while another run is writing to the same archive; try
  again when it ends.

Press Ctrl+C to stop the server.
