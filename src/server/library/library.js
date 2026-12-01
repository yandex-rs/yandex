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
let jobs = [];
let galleriesAt = 0;
let jobStates = '';
let filterText = '';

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
  }
  if (isActiveJob(current)) {
    const queued = current.state === 'queued';
    const stop = element('button', {
      type: 'button', className: 'chip',
      textContent: stopping ? 'Stopping…' : queued ? 'Cancel' : 'Stop',
      disabled: Boolean(stopping),
      title: queued ? 'Remove from the queue' : 'Stop after the current download',
    });
    stop.addEventListener('click', () => {
      stop.disabled = true;
      stop.textContent = queued ? 'Cancelling…' : 'Stopping…';
      stopJob(current.id);
    });
    row.append(stop);
  }
  if (challenge) {
    row.append(element('a', { className: 'chip', href: challenge, target: '_blank', rel: 'noopener noreferrer', textContent: 'Open CAPTCHA' }));
  }
  return row;
}

// A gallery's running and queued searches, or else its last search if it
// failed or was stopped. A finished search needs no row: the counts show it.
function jobRows(name) {
  const mine = jobs.filter(item => item.gallery === name);
  const active = mine.filter(isActiveJob).sort((a, b) => (a.state === 'running' ? -1 : a.position) - (b.state === 'running' ? -1 : b.position));
  if (active.length) return active.map(jobRow);
  const last = mine.at(-1);
  return last && ['failed', 'stopped'].includes(last.state) ? [jobRow(last)] : [];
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
  item.append(...jobRows(gallery.name));
  return item;
}

function render() {
  const images = galleries.reduce((sum, gallery) => sum + gallery.images, 0);
  $('summary').textContent = galleries.length
    ? `${plural(galleries.length, 'gallery', 'galleries')} · ${plural(images, 'image')}`
    : '';
  $('empty').hidden = galleries.length !== 0;
  // The filter is worth its space only once there are a few galleries.
  $('filter').hidden = galleries.length < 6;
  const counts = new Map();
  for (const gallery of galleries) counts.set(titleOf(gallery), (counts.get(titleOf(gallery)) || 0) + 1);
  const needle = filterText.toLocaleLowerCase();
  const shown = needle
    ? galleries.filter(gallery => `${titleOf(gallery)} ${gallery.name}`.toLocaleLowerCase().includes(needle))
    : galleries;
  $('no-match').hidden = !(galleries.length && !shown.length);
  list.replaceChildren(...shown.map(gallery => card(gallery, counts.get(titleOf(gallery)) > 1)));
}

// Called by the shared job watcher after every poll. The gallery list is
// reloaded when a search starts or ends, and every few seconds while one runs.
async function onJobs(list, offline) {
  if (offline) {
    $('summary').textContent = 'Lost contact with yandex --serve. Retrying…';
    return;
  }
  jobs = list;
  const states = list.map(item => `${item.id}:${item.state}`).join(' ');
  const due = list.some(item => item.state === 'running') && Date.now() - galleriesAt > 2000;
  if (states !== jobStates || due || !galleriesAt) {
    try {
      galleries = await api('api/galleries');
      galleriesAt = Date.now();
      jobStates = states;
    } catch {
      return;
    }
  }
  render();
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
    if (started.state === 'queued') {
      // Stay here: the new gallery's card shows its place in the queue.
      newDialog.close();
      $('new-query').value = '';
      $('new-name').value = '';
      refreshJobs();
      return;
    }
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
$('filter-input').addEventListener('input', event => {
  filterText = event.target.value.trim();
  render();
});
watchJobs(onJobs);
