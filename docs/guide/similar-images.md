# Similar images

Any archived image can be used as a *seed*: `yandex` asks Yandex for similar
images, archives them into the same folder, and links them to the seed. Similar
images can be seeds too, so you can explore as deep as you like.

![Animation: choosing an image opens a row of similar images, and choosing one of those opens another row](/diagrams/similar.svg)

| Start from | In the browser | On the command line |
| --- | --- | --- |
| An archived image | [**Find similar images**](#from-the-gallery) | [`--similar-to IMAGE_ID`](#from-the-command-line) |
| A picture on your computer | [Upload, drop, or paste it](#search-by-image) | [`--similar-to-file FILE`](#search-by-image) |
| A picture on the web | [Enter its address](#search-by-image) | Download it first |

## From the gallery

With the [local server](./server) running, open a gallery and an image, and choose
**Find similar images**. Pick how many result pages to read and how many new
images to save at most, then start the search. Results appear in the gallery
while the search runs; **Show** opens them.

![The viewer with similar images](/similar.png)

Without the server, use **Copy similar-images command** in the viewer. It
always uses the image on screen, including one you reached through another
image’s similar results. Run the command from the archive folder, then refresh
the gallery.

## Search by image

Start from a picture on your computer instead of an archived image.

- **In the browser** (with the [local server](./server)): click the upload icon
  in the upper-right corner, drop a picture anywhere on the page, or paste one
  from the clipboard with <kbd>Ctrl</kbd>+<kbd>V</kbd> (<kbd>⌘</kbd>+<kbd>V</kbd>
  on a Mac). On the
  home page the picture starts a new gallery; inside a gallery it is added to
  that gallery. Or type the web address of a picture instead; the local server
  downloads it. The gallery opens on your picture while its similar images
  arrive.
- **On the command line:**

  ```sh
  yandex --similar-to-file fox.jpg --output foxes --offline --progress
  ```

The picture is stored in the archive like any other image (as `upload:<id>` in
the index), and the CLI prints its image ID before searching. It is uploaded
to Yandex the way the site’s “search by image” form does. JPEG, PNG, GIF, WebP, and BMP files up to `max_image_mib` are
accepted, including large photos such as 4000×6000 or 108-megapixel camera files. A
picture larger than 1600 pixels per side or 4 MiB (and any BMP) is sent to
Yandex as a smaller JPEG copy with its orientation applied, which uploads faster
and searches just as well; the archive keeps the original untouched.
Later searches for the same picture upload it again, because it has no public
URL.

## From the command line

```sh
yandex --similar-to IMAGE_ID --output . --offline --progress --max-pages 2 --limit 100
```

`IMAGE_ID` is the 64-character SHA-256 shown under **I** in the viewer. Results
that are already in the archive are linked without another download. Add
`--config` to reuse your file rules.

## Where the results come from

```text
 public URL? ── no (uploaded) ──► 2. reverse search by file
     │ yes
     ▼
 has search text? ───── no ─────► 2. reverse search by URL
     │ yes                                  ▲
     ▼                                      │
 1. image viewer ─── nothing related ───────┘
     │ related images
     ▼
 archived and linked to the image
```

1. **The image viewer.** If the image came from a text search, `yandex` opens it
   the way Yandex does when you click a result on that search page
   (`img_url=…&rpt=simage&text=…`), and follows the related images shown around
   and below it, loading more as a browser would while scrolling. These are
   usually the most relevant results.
2. **Reverse image search.** For an uploaded picture, the file is uploaded
   again. Otherwise, if the image has no search text (for example, it
   was itself found by reverse search), or the viewer shows no related images,
   `yandex` searches by the image’s URL instead (`/search?url=…`), with the
   page and image limits that are left. The progress output says when this
   happens.

The two methods return different images. Similar images found through the
viewer keep the original search text, so their own similar images use the
viewer too.

A verification challenge or rate limit stops the search rather than switching
methods. Pages loaded by the viewer count toward `--max-pages`; the fallback
always gets at least one page.

To use one specific page, pass its full URL — an image viewer URL copied from
the browser after clicking a result, or a dedicated similar-results URL:

```sh
yandex --similar-to IMAGE_ID '<Yandex viewer or similar-results URL>' \
  --output . --offline --progress
```

If verification is needed, follow [Verification challenges](./verification),
keeping `--similar-to` and the archive folder when you import a saved page.
