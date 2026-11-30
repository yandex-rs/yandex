// Actions that need `yandex --serve`: move, delete, and find similar images.
// Only a page served by `yandex --serve` carries a token. Opened from disk,
// or with the server stopped, the management buttons never appear.
const serverToken = document.querySelector('meta[name="yandex-server"]')?.content;
let busy = false;

async function api(path, body) {
  const response = await fetch(path, {
    method: body ? 'POST' : 'GET',
    headers: { 'X-Archive-Token': serverToken, ...(body ? { 'Content-Type': 'application/json' } : {}) },
    body: body ? JSON.stringify(body) : undefined,
    cache: 'no-store',
  });
  const result = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(result.error || `The server answered ${response.status}.`);
  return result;
}

let serverReady = false;
let serverDefaults = { max_pages: 2, limit: 100 };
if (serverToken && /^https?:$/.test(location.protocol)) {
  api('/api/status').then(status => {
    serverReady = true;
    serverDefaults = { max_pages: status.max_pages || 2, limit: status.limit || 100 };
    manageGroup.hidden = false;
    if (levels.length) render();
    pollJob();
  }, () => {});
}

const session = {
  get(key) {
    try { return sessionStorage.getItem(key); } catch { return null; }
  },
  set(key, value) {
    try { sessionStorage.setItem(key, value); } catch { /* unavailable */ }
  },
};

// Similar-image search settings, remembered between searches.
const SETTINGS_KEY = 'yandex-gallery:similar-settings';
let similarTarget = null;

function openSimilarDialog(item) {
  if (!serverReady || !item?.command) return;
  similarTarget = item;
  let saved = null;
  try {
    saved = JSON.parse(localStorage.getItem(SETTINGS_KEY) || 'null');
  } catch {
    saved = null;
  }
  similarPages.value = saved?.max_pages || serverDefaults.max_pages;
  similarLimit.value = saved?.limit || serverDefaults.limit;
  $('similar-preview').src = item.path;
  similarError.hidden = true;
  similarDialog.showModal();
  similarPages.focus();
  similarPages.select();
}

function readNumber(input, label) {
  const value = Number(input.value);
  const [min, max] = [Number(input.min), Number(input.max)];
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`${label} must be a whole number from ${min} to ${max.toLocaleString()}.`);
  }
  return value;
}

similarForm.addEventListener('submit', async event => {
  event.preventDefault();
  similarError.hidden = true;
  try {
    const settings = {
      max_pages: readNumber(similarPages, 'Result pages'),
      limit: readNumber(similarLimit, 'New images'),
    };
    try {
      localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
    } catch {
      // Remembering settings is optional.
    }
    const job = await api('/api/similar', { id: similarTarget.id, ...settings });
    similarDialog.close();
    showJob(job);
    pollJob();
  } catch (error) {
    similarError.textContent = error.message || String(error);
    similarError.hidden = false;
  }
});
$('similar-cancel').addEventListener('click', () => similarDialog.close());
similarDialog.addEventListener('click', event => {
  if (event.target === similarDialog) similarDialog.close();
});
find.addEventListener('click', () => openSimilarDialog(current()));

// Progress of the background search, polled while it runs. New results are
// merged into the page as they arrive, so they can be browsed right away.
const DISMISSED_KEY = 'yandex-gallery:dismissed-job';
const DATA_INTERVAL = 2500;
let jobTimer = 0;
let shownJob = null;
let mergedCount = -1;
let mergedAt = 0;

const jobFound = job => job.saved + job.review;

function showJob(job) {
  shownJob = job;
  if (!job || (job.state !== 'running' && session.get(DISMISSED_KEY) === String(job.id))) {
    jobCard.hidden = true;
    return;
  }
  const seed = byId.get(job.seed);
  const thumb = $('job-thumb');
  thumb.hidden = !seed;
  if (seed && thumb.getAttribute('src') !== seed.path) thumb.src = seed.path;
  const found = jobFound(job);
  const running = job.state === 'running';
  const link = $('job-link');
  let title;
  let detail;
  link.hidden = true;
  if (running) {
    title = 'Finding similar images…';
    detail = `Page ${Math.max(job.page, 1)} of ${job.max_pages} · ${job.attempt} of ${job.limit} checked · ${found} new`;
    $('job-fill').style.width = `${Math.min(100, (job.attempt / job.limit) * 100)}%`;
  } else if (job.state === 'failed') {
    title = 'Similar search failed';
    detail = job.error || 'Unknown error.';
    if (job.challenge) {
      link.href = job.challenge;
      link.hidden = false;
    }
  } else {
    title = found ? `Found ${plural(found, 'new similar image')}` : 'No new similar images';
    detail = [
      job.state === 'stopped' && 'Stopped early',
      job.linked && `${job.linked} already in the archive`,
      job.duplicates && plural(job.duplicates, 'duplicate'),
      job.unavailable && `${job.unavailable} unavailable`,
    ].filter(Boolean).join(' · ') || (found ? 'Added to the archive.' : 'Nothing new to add.');
  }
  // "Show" opens the seed's similar images, including results still arriving.
  $('job-show').hidden = !(seed && children(seed).length);
  $('job-stop').hidden = !running;
  $('job-dismiss').hidden = running;
  $('job-title').textContent = title;
  $('job-detail').textContent = detail;
  $('job-detail').title = detail;
  jobCard.dataset.state = job.state;
  jobCard.hidden = false;
}

async function refreshData() {
  mergeData(await api('/api/data'));
  mergedAt = Date.now();
  refreshHeader();
  refreshGrid(shown);
  if (viewer.open) applyRoute();
}

async function pollJob() {
  clearTimeout(jobTimer);
  try {
    const job = await api('/api/job');
    const running = job?.state === 'running';
    const count = job ? jobFound(job) + job.linked + job.duplicates : 0;
    if (job && count !== mergedCount && (!running || Date.now() - mergedAt > DATA_INTERVAL)) {
      mergedCount = count;
      await refreshData();
    }
    showJob(job);
    if (running) jobTimer = setTimeout(pollJob, 1000);
  } catch {
    if (shownJob?.state === 'running') {
      $('job-detail').textContent = 'Lost contact with yandex --serve. Retrying…';
      jobTimer = setTimeout(pollJob, 3000);
    }
  }
}

$('job-stop').addEventListener('click', async () => {
  await api('/api/job/stop', {}).catch(() => {});
  pollJob();
});
$('job-show').addEventListener('click', () => {
  const job = shownJob;
  const seed = job && byId.get(job.seed);
  const related = seed ? children(seed) : [];
  if (!related.length) return;
  if (job.state !== 'running') session.set(DISMISSED_KEY, String(job.id));
  if (levels.length > 1 && level().parent === seed) return;
  navigate({ image: related[0].id, via: [seed.id] }, { push: true });
  if (job.state !== 'running') jobCard.hidden = true;
});
$('job-dismiss').addEventListener('click', () => {
  if (shownJob) session.set(DISMISSED_KEY, String(shownJob.id));
  jobCard.hidden = true;
});


async function manageCurrent(action) {
  if (manageGroup.hidden || busy || !levels.length) return;
  const item = current();
  if (action === 'move') action = item.status === 'review' ? 'keep' : 'review';
  if (action === 'delete' && !confirm(
    `Delete image ${item.order + 1}?\n\nThe file is removed from disk. The index keeps its URL, so later runs will not download it again.`,
  )) return;
  const { items: entries, index } = level();
  const chain = via();
  busy = true;
  manageGroup.setAttribute('aria-busy', 'true');
  try {
    const state = await api('/api/manage', { id: item.id, action });
    item.status = state.status;
    item.path = state.path;
    if (!item.path) {
      byId.delete(item.id);
      similar.delete(item.id);
      for (const [seed, related] of similar) {
        const rest = related.filter(entry => entry !== item);
        if (rest.length) similar.set(seed, rest);
        else similar.delete(seed);
      }
    }
    refreshHeader();
    refreshGrid(shown);
    showToast(element('span', {
      textContent: action === 'delete' ? `Deleted image ${item.order + 1}.` : `Moved image ${item.order + 1} to ${STATUS_LABELS[item.status]}.`,
    }));
    toastTimer = setTimeout(hideToast, 3000);
    // Stay on the image if it still belongs here; otherwise show its neighbor.
    if (buildLevels(list, item.id, chain)) {
      navigate({ image: item.id, via: chain });
    } else {
      const neighbor = [...entries.slice(index + 1), ...entries.slice(0, index).reverse()]
        .find(entry => entry.path && buildLevels(list, entry.id, chain));
      if (neighbor) navigate({ image: neighbor.id, via: chain });
      else if (chain.length) navigate({ image: chain[chain.length - 1], via: chain.slice(0, -1) });
      else closeViewer();
    }
  } catch (error) {
    showToast(element('span', {
      textContent: `${error.message || error} Is yandex --serve still running?`,
    }));
  } finally {
    busy = false;
    manageGroup.removeAttribute('aria-busy');
  }
}

moveButton.addEventListener('click', () => manageCurrent('move'));
deleteButton.addEventListener('click', () => manageCurrent('delete'));
