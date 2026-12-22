# Choose an input

The positional argument is a text query or a Yandex Images URL. The kind of URL
decides what is archived:

| You pass | You archive | Typical sign in the URL |
| --- | --- | --- |
| [Text query](#text-query) | The results of that search | – |
| [Results URL](#results-url) | The same results, with the filters you set in the browser | `text=…` |
| [Viewer URL](#single-image-viewer-or-similar-results-url) | The related images around one result | `img_url=…` or `rpt=simage` |
| [Similar-results URL](#single-image-viewer-or-similar-results-url) | The images similar to a picture | `cbir_page=similar` |

Starting from a picture on your computer instead? See
[Search by image](./similar-images#search-by-image).

## Text query

Pass it as one shell argument. Search filters are sent to Yandex as hints:

```sh
yandex "Macro photography nature" --orientation vertical --kind photo \
  --color orange --size large --format png --output nature-filtered --offline
```

Use `--domain` to search another supported site:

| `yandex.com` | `yandex.ru` | `yandex.by` | `yandex.kz` | `yandex.com.tr` | `yandex.co.il` |
| :---: | :---: | :---: | :---: | :---: | :---: |
| default | ✓ | ✓ | ✓ | ✓ | ✓ |

## Results URL

Paste a results URL to keep the search and filters you used in the browser.
Quote it so the shell does not interpret `&` or `?`:

```sh
yandex 'https://yandex.com.tr/gorsel/search?from=tabbar&text=Macro+photography+nature' \
  --output nature --offline
```

Pasted URLs use their own host; `www.` variants are accepted. Explicit search
flags override matching parameters in text-search URLs.

## Single-image viewer or similar-results URL

Copy and quote the **whole URL**, including its query parameters (for example
`rpt=simage` for a viewer, or `cbir_page=similar` for dedicated similar
results). These inputs archive the related results, not the image itself.

To link the results to an image you already archived, use
[`--similar-to`](./similar-images#from-the-command-line).

## How discovery works

Discovery reads results embedded in the page and can follow a same-site
related-results feed advertised by a viewer page. These web formats are
undocumented and may change. The CLI does not run browser scripts or read
browser cookies. If a listing needs browser-only state or verification, use the
[saved-page workflow](./verification#import-a-browser-saved-results-page).
