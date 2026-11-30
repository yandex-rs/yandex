# Similar images

Any archived image can be used as a *seed*: `yandex` asks Yandex for similar
images, archives them into the same folder, and links them to the seed. Similar
images can be seeds too, so you can explore as deep as you like.

![The viewer with similar images](/similar.png)

## From the gallery

With the [local server](./server) running, open a gallery and an image, and choose
**Find similar images**. Pick how many result pages to read and how many new
images to save at most, then start the search. Results appear in the gallery
while the search runs; **Show** opens them.

Without the server, use **Copy similar-images command** in the viewer. It
always uses the image on screen, including one you reached through another
image’s similar results. Run the command from the archive folder, then refresh
the gallery.

## From the command line

```sh
yandex --similar-to IMAGE_ID --output . --offline --progress --max-pages 2 --limit 100
```

`IMAGE_ID` is the 64-character SHA-256 shown under **I** in the viewer. The
command reverse-searches the archived original URL. Results that are already
in the archive are linked without another download. Add `--config` to reuse your
file rules.

If Yandex cannot reverse-search the original URL, open the dedicated
similar-results page in a browser and pass its full URL:

```sh
yandex --similar-to IMAGE_ID '<Yandex similar-results URL>' \
  --output . --offline --progress
```

If verification is needed, follow [Verification challenges](./verification),
keeping `--similar-to` and the archive folder when you import a saved page.
