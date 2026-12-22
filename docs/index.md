---
layout: home
title: A local archive for Yandex Images

hero:
  name: yandex
  text: Your image searches, archived locally
  tagline: Save original files from Yandex Images to your own disk, then browse them in a fast offline gallery. No account, no browser automation, no cloud.
  image:
    src: /logo.svg
    alt: yandex logo
  actions:
    - theme: brand
      text: Get started
      link: /guide/getting-started
    - theme: alt
      text: Explore the gallery
      link: /guide/gallery
    - theme: alt
      text: GitHub
      link: https://github.com/yandex-rs/yandex

features:
  - icon: <svg viewBox="0 0 24 24"><path d="M12 4v11m-4.5-4.5L12 15l4.5-4.5M5 19h14"/></svg>
    title: Originals, not previews
    details: Downloads the full-size original of every result and verifies it decodes. A thumbnail is never saved in its place.
  - icon: <svg viewBox="0 0 24 24"><rect x="3.5" y="4.5" width="17" height="15" rx="2"/><path d="m3.5 16 5-5 4 4 3-3 5 5"/><circle cx="15.5" cy="9" r="1.5"/></svg>
    title: Offline gallery
    details: One self-contained index.html with a justified grid, filters, sorting, a full-screen viewer, and light and dark themes.
  - icon: <svg viewBox="0 0 24 24"><rect x="4" y="8" width="12" height="12" rx="2"/><path d="M8 4h10a2 2 0 0 1 2 2v10"/></svg>
    title: Similar images, as deep as you like
    details: Find images similar to any archived one, or to a picture you upload, then press ↓ to explore them, and ↓ again for theirs.
  - icon: <svg viewBox="0 0 24 24"><path d="M4 12a8 8 0 0 1 14-5.3M20 12a8 8 0 0 1-14 5.3"/><path d="M18 3v4h-4M6 21v-4h4"/></svg>
    title: Resumable and safe to stop
    details: Every image is checkpointed. Press Ctrl+C at any time and the index and gallery are saved; rerun to continue.
  - icon: <svg viewBox="0 0 24 24"><rect x="3.5" y="5" width="17" height="12" rx="2"/><path d="M8 21h8M12 17v4"/><path d="m8 10 2 2-2 2M12.5 14H16"/></svg>
    title: Run it from the browser
    details: yandex --serve, or one docker run, gives you a home page of galleries. Create new ones from a search, curate, and find similar images.
  - icon: <svg viewBox="0 0 24 24"><path d="M12 3 5 6v5c0 4.5 3 8.5 7 10 4-1.5 7-5.5 7-10V6z"/><path d="m9 12 2 2 4-4"/></svg>
    title: Private by design
    details: Runs on your machine, reads no browser cookies, and keeps the gallery free of remote resources. Model evaluation is strictly opt-in.
---

<div class="yx-home">

<section class="yx-section">

## Three steps to your first archive

<p class="yx-lead">Install the command-line tool with Cargo, search, and open the gallery. That's it.</p>

<div class="yx-steps">
<div class="yx-step">
<span class="yx-num">1</span>
<h3>Install</h3>
<p>Requires Rust 1.89 or newer.</p>

```sh
cargo install yandex
```

</div>
<div class="yx-step">
<span class="yx-num">2</span>
<h3>Archive a search</h3>
<p>Any text query or Yandex Images URL.</p>

```sh
yandex "macro nature" \
  -o nature --offline
```

</div>
<div class="yx-step">
<span class="yx-num">3</span>
<h3>Browse</h3>
<p>Open the gallery from disk, or serve the folder.</p>

```sh
open nature/index.html
yandex --serve
```

</div>
</div>

</section>

<section class="yx-section">

## How a run works

<p class="yx-lead">Each result is downloaded, checked, and filed before the next one starts.</p>

<img class="yx-diagram" src="/diagrams/pipeline.svg" alt="Read results, get each original, check it, then store it in images, in review, or only in the index. The index and gallery are saved after every image." loading="lazy">

</section>

<section class="yx-section">

## A gallery that works without the internet

<p class="yx-lead">Filter, sort, and browse thousands of images. Keyboard-first, touch-friendly, and it remembers where you were when you refresh.</p>

<div class="yx-shots">
<figure class="yx-shot">
<img src="/gallery.png" alt="The offline gallery: a justified grid of archived photos with status filters, search, and sorting" loading="lazy">
<figcaption><strong>Grid.</strong> Justified rows, status and shape filters, text search, and sorting — loaded in batches for large archives.</figcaption>
</figure>
<figure class="yx-shot">
<img src="/similar.png" alt="The full-screen viewer showing a photo with its similar images" loading="lazy">
<figcaption><strong>Viewer.</strong> ← → to browse, ↓ for similar images, ↑ to go back. The original is always one click away.</figcaption>
</figure>
</div>

</section>

<section class="yx-section">

## Follow similar images

<p class="yx-lead">Press ↓ on any image to see its similar images, and ↓ again for theirs.</p>

<img class="yx-diagram" src="/diagrams/similar.svg" alt="Animation: choosing an image opens a row of similar images, and choosing one of those opens another row" loading="lazy">

</section>

<section class="yx-section">

## Clear progress, readable results

<p class="yx-lead">A live status line while it works, and a summary you can read at a glance. Pipe it, and you get JSON instead.</p>

<img class="yx-diagram" src="/diagrams/terminal.svg" alt="Animation: one command reads two results pages, saves 56 originals, and prints a summary with a link to the gallery" loading="lazy">

</section>

<section class="yx-cta">

## Ready to build your archive?

<p>Read the guide, or jump straight to the command-line reference.</p>

<a class="primary" href="./guide/getting-started">Get started</a>
<a class="secondary" href="./reference/cli">CLI reference</a>

</section>

</div>
