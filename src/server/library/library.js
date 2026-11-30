// The library page of `yandex --serve`: every gallery in the served folder,
// and new galleries from a search query. `$`, `element`, `api`, and the theme
// switch come from the shared gallery scripts.
const list = $('galleries');
const newDialog = $('new-dialog');
const newForm = $('new-form');
const newError = $('new-error');
const SETTINGS_KEY = 'yandex-gallery:search-settings';
const PICTURE = '<rect x="3.5" y="4.5" width="17" height="15" rx="2"/><path d="m3.5 16 5-5 4 4 3-3 5 5"/><circle cx="15.5" cy="9" r="1.5"/>';
let defaults = { max_pages: 2, limit: 100 };
let galleries = [];
let job = null;
let timer = 0;

const galleryUrl = name => `g/${encodeURIComponent(name)}/`;

function ago(seconds) {
  const elapsed = Date.now() / 1000 - seconds;
  const format = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });
  for (const [unit, size] of [['day', 86400], ['hour', 3600], ['minute', 60]]) {
    if (elapsed >= size) return format.format(-Math.floor(elapsed / size), unit);
  }
  return 'just now';
}

function jobRow(current) {
  const { title, detail, progress, stopping, challenge } = describeJob(current);
  const text = element('div', { className: 'card-job-text' },
    element('span', { className: 'card-job-title', textContent: title }),
    element('span', { className: 'muted', textContent: detail, title: detail }));
  const row = element('div', { className: `card-job ${current.state}` }, text);
  if (current.state === 'running') {
    const fill = element('span');
    fill.style.width = `${progress * 100}%`;
    text.append(element('div', { className: 'bar' }, fill));
    const stop = element('button', { type: 'button', className: 'chip', textContent: stopping ? 'Stopping…' : 'Stop', disabled: Boolean(stopping) });
    stop.addEventListener('click', async () => {
      stop.disabled = true;
      stop.textContent = 'Stopping…';
      await api('api/job/stop', {}).catch(() => {});
      refresh();
    });
    row.append(stop);
  }
  if (challenge) {
    row.append(element('a', { className: 'chip', href: challenge, target: '_blank', rel: 'noopener noreferrer', textContent: 'Open CAPTCHA' }));
  }
  return row;
}

const titleOf = gallery => gallery.title || (gallery.name === '~' ? 'This folder' : gallery.name);

function card(gallery, repeated) {
  const title = titleOf(gallery);
  const cover = element('div', { className: 'cover' },
    gallery.cover
      ? element('img', { src: galleryUrl(gallery.name) + gallery.cover, alt: '', loading: 'lazy', decoding: 'async' })
      : svg(PICTURE));
  const meta = [
    plural(gallery.images, 'image'),
    gallery.review && `${gallery.review.toLocaleString()} in review`,
    gallery.updated && ago(gallery.updated),
  ].filter(Boolean).join(' · ');
  const item = element('li', { className: 'card' },
    element('a', { href: galleryUrl(gallery.name) }, cover,
      element('div', { className: 'card-body' },
        element('div', { className: 'card-title', title }, title,
          // Tell galleries of the same search apart by their folder.
          repeated && gallery.name !== title ? element('span', { className: 'card-folder', textContent: ` · ${gallery.name}` }) : null),
        element('div', { className: 'card-meta', textContent: meta }))));
  item.dataset.name = gallery.name;
  // A running search, or the last one if it failed or was stopped. A finished
  // search needs no row: the counts above already show its result.
  if (job && job.gallery === gallery.name && ['running', 'failed', 'stopped'].includes(job.state)) {
    item.append(jobRow(job));
  }
  return item;
}

function render() {
  const images = galleries.reduce((sum, gallery) => sum + gallery.images, 0);
  $('summary').textContent = galleries.length
    ? `${plural(galleries.length, 'gallery', 'galleries')} · ${plural(images, 'image')}`
    : '';
  $('empty').hidden = galleries.length !== 0;
  const counts = new Map();
  for (const gallery of galleries) counts.set(titleOf(gallery), (counts.get(titleOf(gallery)) || 0) + 1);
  list.replaceChildren(...galleries.map(gallery => card(gallery, counts.get(titleOf(gallery)) > 1)));
}

async function refresh() {
  clearTimeout(timer);
  try {
    [galleries, job] = await Promise.all([api('api/galleries'), api('api/job')]);
  } catch {
    $('summary').textContent = 'Lost contact with yandex --serve. Retrying…';
    timer = setTimeout(refresh, 3000);
    return;
  }
  render();
  if (job?.state === 'running') timer = setTimeout(refresh, 1500);
}

function openNew() {
  const saved = stored.get(SETTINGS_KEY);
  $('new-pages').value = saved?.max_pages || defaults.max_pages;
  $('new-limit').value = saved?.limit || defaults.limit;
  newError.hidden = true;
  newDialog.showModal();
  $('new-query').focus();
}

newForm.addEventListener('submit', async event => {
  event.preventDefault();
  newError.hidden = true;
  const submit = newForm.querySelector('[type=submit]');
  try {
    const query = $('new-query').value.trim();
    if (!query) throw new Error('Enter search text or a Yandex Images URL.');
    const settings = {
      max_pages: wholeNumber($('new-pages'), 'Result pages'),
      limit: wholeNumber($('new-limit'), 'Images'),
    };
    stored.set(SETTINGS_KEY, settings);
    submit.disabled = true;
    const name = $('new-name').value.trim();
    const started = await api('api/galleries', { query, ...(name ? { name } : {}), ...settings });
    // Open the new gallery right away; it fills up while the search runs.
    location.href = galleryUrl(started.gallery);
  } catch (error) {
    newError.textContent = error.message || String(error);
    newError.hidden = false;
  } finally {
    submit.disabled = false;
  }
});
newForm.addEventListener('input', () => {
  newError.hidden = true;
});
$('new').addEventListener('click', openNew);
$('empty-new').addEventListener('click', openNew);
$('new-cancel').addEventListener('click', () => newDialog.close());
newDialog.addEventListener('click', event => {
  if (event.target === newDialog) newDialog.close();
});

api('api/status').then(status => {
  defaults = { max_pages: status.max_pages || 2, limit: status.limit || 100 };
  // An uploaded picture starts a new gallery, which opens on it.
  enableUpload({
    button: $('upload'),
    endpoint: 'api/uploads',
    newGallery: true,
    maxBytes: status.max_upload,
    defaults: () => defaults,
    onStarted: job => {
      location.href = `${galleryUrl(job.gallery)}#image=${job.seed}`;
    },
  });
}, () => {});
refresh();
