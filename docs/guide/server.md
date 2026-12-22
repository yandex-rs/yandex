# Local server

The offline gallery is read-only. To create galleries and curate them from the
browser, serve a folder:

```sh
yandex --serve --output galleries            # http://localhost:8787/
yandex --serve --output galleries --port 0   # any free port
```

The folder is created if it does not exist. Open the printed address.

```text
galleries/               http://localhost:8787/
├── red-fox/        ◄──► /g/red-fox/        one page per gallery
│   ├── index.json
│   ├── index.html
│   ├── images/
│   └── review/
└── macro-nature/   ◄──► /g/macro-nature/
```

## Galleries

The home page lists every gallery in the folder: each subfolder that contains
an archive, and the folder itself if it is one. Cards show a cover image, the
number of images, and when the gallery last changed. Click a card to open the
gallery; the back button in its header brings you back to all galleries. Once
there are a few galleries, **Filter galleries** in the header narrows the list
by title or folder.

### Create a gallery

Choose **New gallery**, then enter:

- **Search** — search text, or a Yandex Images search, viewer, or
  similar-results URL (see [Choose an input](./inputs)).
- **Folder name** — optional. By default it is made from the search, such as
  `red-fox`; a number is added if the folder already exists.
- **Result pages** and **Images, at most** — the same limits as `--max-pages`
  and `--limit`.

The new gallery opens right away and fills up while the search runs. A
progress card shows the page and counts, with a **Stop** button. The same
progress appears on the gallery’s card on the home page. If another search is
running, the new gallery is created and its search waits in the queue; the
home page stays open so you can queue more.

## Search by image

Click the upload icon in the upper-right corner, drop a picture anywhere on the
page, or paste one with <kbd>Ctrl</kbd>+<kbd>V</kbd> (<kbd>⌘</kbd>+<kbd>V</kbd>
on a Mac), for example a screenshot or an image copied in a browser. Choose the result pages and the maximum number of images; on the home
page you can also name the new gallery’s folder. The gallery opens on your
picture, and its similar images appear while the search runs. See
[Search by image](./similar-images#search-by-image).

## Find similar images

In a gallery, open an image and choose **Find similar images**, or press
<kbd>↓</kbd> on an image that has no similar images yet. Pick the number
of result pages and the maximum number of new images. The dialog remembers your
last values. Results are merged into the page as they arrive: **Show** opens the
similar images found so far, and the list grows while you browse. See
[Similar images](./similar-images).

## Queued searches

![A queued search runs when its turn comes. It ends as done, stopped, or failed. At a CAPTCHA it pauses until Continue or Stop. A failed search can be tried again.](/diagrams/search-states.svg)

You can start a search at any time. One search runs at a time, across all
galleries, which keeps the request rate to Yandex modest. A search started while
another runs waits in a queue and starts automatically when the ones ahead of it
end; its card says **Queued** and how many searches are ahead. Up to 20 searches
can wait at once.

The activity button in the header of every page shows what runs and how many
searches wait (for example **Searching +2**). Click it to see every running,
queued, and recent search across galleries, grouped as **Now**, **Up next**,
and **Recent**, with links to their galleries and the same buttons as the
cards. **Clear finished** hides finished searches from the list.

A picture uploaded into a gallery that a queued or running search uses is
stored when its own search starts.

## Stop a search

**Stop** asks the search to end after the current download. The card shows
**Stopping…** right away, then **Stopped** with what was found; everything
saved so far is kept. **Cancel** removes a queued search before it starts.

## If Yandex asks for a CAPTCHA

The search pauses instead of failing. Its card, the activity button (which
turns amber and reads **CAPTCHA**), and the browser tab title all say so.

1. Click **Open CAPTCHA** and solve it in the new tab.
2. Come back and click **Continue**. The server repeats the blocked request and
   the search carries on where it stopped.

The server uses its own connection, so Yandex may ask again; the card then says
**Yandex still wants a CAPTCHA**. Wait a few minutes before you continue. A
paused search waits up to 30 minutes, and the queue waits with it; **Stop**
ends it and keeps what was found. If a search fails, including after a CAPTCHA,
**Try again** queues it again with the same settings. Galleries and images
found before the CAPTCHA are always kept.

## Move or delete

| Action | File | `index.json` |
| --- | --- | --- |
| **Move to Review** | `images/` → `review/` | `review` |
| **Move to Kept** | `review/` → `images/` | `keep` |
| **Delete**, or the <kbd>Delete</kbd> key | Removed after you confirm | `discard`, so later runs do not download its URL again |

`index.html` on disk is updated too, so the offline copy stays current.

## Settings

Searches use the settings of the server: pass `--config settings.toml` to
`--serve` to set the domain, file rules, evaluation, or request delay. The
result-page and image limits come from the dialogs.

## Security

::: danger Keep the server on your own machine
It has no accounts: anyone who can reach the port can create, change, and
delete galleries.
:::

- By default the server listens on `127.0.0.1` only. `--bind 0.0.0.0` listens
  on every interface; use it [in a container](./docker), and publish the port on
  `127.0.0.1`.
- Requests must use `localhost`, a loopback address, or the exact bind address
  as their host name, which blocks DNS-rebinding pages.
- Only archive files are served, and folder names are limited to one plain path
  segment.
- Changes need a token that only pages from this server receive. These buttons
  never appear when `index.html` is opened from disk.
- A change is refused while another run is writing to the same archive; try
  again when it ends.

Press <kbd>Ctrl</kbd>+<kbd>C</kbd> to stop the server.
