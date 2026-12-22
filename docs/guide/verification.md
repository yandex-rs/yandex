# Verification challenges

Yandex sometimes asks for a CAPTCHA. The CLI prints the exact URL to open in
your browser (the results URL for an inline challenge). It may contain
temporary verification state; do not share it.

Complete verification yourself in the browser. The CLI does not automate
verification, use browser cookies, or accept a verification code. With
`--serve`, a search pauses at a CAPTCHA and the page offers **Open CAPTCHA** and
**Continue** instead; see [Local server](./server#if-yandex-asks-for-a-captcha).

## What to do

```text
 CAPTCHA ──► solve it in your browser ──► Continue
                                             │
                       ┌─────────────────────┴───┐
                       ▼                         ▼
               the run carries on          still blocked?
                                           save the results page
                                           and import it instead
```

## Choices at the prompt

| `--on-challenge` | Behavior |
| --- | --- |
| `auto` (default) | Prompts only when stdin and stderr are terminals. |
| `prompt` | Always prompts, and requires a terminal. |
| `stop` | Never prompts. |

Stopping exits with an error and keeps completed entries.

| Key | Choice | What it does |
| --- | --- | --- |
| <kbd>o</kbd> | **Open** | Opens the CAPTCHA in your default browser. |
| <kbd>Enter</kbd> or <kbd>r</kbd> | **Continue** | Repeats the blocked request. Press it after solving the CAPTCHA. |
| <kbd>i</kbd> | **Import now** | If offered, asks for the results URL and saved HTML described below, and continues from that page. |
| <kbd>q</kbd> | **Stop** | Keeps completed work, so you can import later. |

**Continue** uses the CLI's own HTTP session. Browser verification may belong to
a separate session, so the retry can still be blocked. At most three manual
retries are allowed per request.

## Import a browser-saved results page

1. After verification, wait for the browser to show the results. Copy the
   **results URL** from the address bar, not the `showcaptcha` URL.
2. On that page, use **Save Page As → HTML only**, for example `results.html`.
   Use a text-search or dedicated similar-results page, not a screenshot,
   CAPTCHA, single-image viewer, or the archive’s own `index.html`.
3. Import into the same folder, with the same `--config` and `--similar-to` as
   before. After `--similar-to-file`, use `--similar-to` with the image ID that
   the CLI printed when it added your picture:

   ```sh
   yandex '<results URL copied from the browser>' --from-html results.html \
     --output nature --offline --progress
   ```

The CLI reads one saved listing and still downloads new originals from their
hosts; it cannot fetch originals that need separate authentication. Search
filters are already in the page; local file and evaluation settings still
apply. If the attempt limit leaves items unprocessed, rerun with the same file
or raise the limit. If the page has a next link, the CLI prints it for you to
open and save. Saved HTML can contain private browsing state; keep it local.
