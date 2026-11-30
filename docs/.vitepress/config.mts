import { defineConfig } from 'vitepress'

// GitHub Pages serves the site from /<repository>/. The workflow sets
// DOCS_BASE from the repository name; use "/" for a custom domain.
const base = process.env.DOCS_BASE ?? '/yandex/'
const repository = 'https://github.com/yandex-rs/yandex'

export default defineConfig({
  base,
  lang: 'en-US',
  title: 'yandex',
  titleTemplate: ':title · yandex',
  description:
    'Archive Yandex Images results on your own disk and browse them in a fast offline gallery.',
  cleanUrls: true,
  // The guides link to the local server at http://localhost:8787/.
  ignoreDeadLinks: 'localhostLinks',
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: `${base}logo.svg` }],
    ['meta', { name: 'theme-color', content: '#2563eb' }],
    ['meta', { property: 'og:title', content: 'yandex — a local archive for Yandex Images' }],
    ['meta', { property: 'og:image', content: `${base}gallery.png` }],
  ],
  themeConfig: {
    logo: { src: '/logo.svg', alt: '' },
    nav: [
      { text: 'Guide', link: '/guide/getting-started', activeMatch: '/guide/' },
      { text: 'Reference', link: '/reference/cli', activeMatch: '/reference/' },
      { text: 'crates.io', link: 'https://crates.io/crates/yandex' },
    ],
    sidebar: [
      {
        text: 'Start here',
        items: [
          { text: 'Getting started', link: '/guide/getting-started' },
          { text: 'Choose an input', link: '/guide/inputs' },
          { text: 'Runs, limits, and resuming', link: '/guide/runs' },
          { text: 'Configuration', link: '/guide/configuration' },
        ],
      },
      {
        text: 'Gallery',
        items: [
          { text: 'Offline gallery', link: '/guide/gallery' },
          { text: 'Similar images', link: '/guide/similar-images' },
          { text: 'Local server', link: '/guide/server' },
          { text: 'Docker', link: '/guide/docker' },
        ],
      },
      {
        text: 'More',
        items: [
          { text: 'Verification challenges', link: '/guide/verification' },
          { text: 'Model evaluation', link: '/guide/evaluation' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'Command line', link: '/reference/cli' },
          { text: 'Archive format', link: '/reference/archive-format' },
          { text: 'Rust library', link: '/reference/library' },
        ],
      },
    ],
    socialLinks: [{ icon: 'github', link: repository }],
    search: { provider: 'local' },
    editLink: {
      pattern: `${repository}/edit/main/docs/:path`,
      text: 'Edit this page on GitHub',
    },
    outline: { level: [2, 3] },
    footer: {
      message:
        'Released under the MIT License. Not affiliated with or endorsed by Yandex LLC.',
    },
  },
})
