// Small DOM helpers and the `yandex --serve` API client, shared by the gallery
// and the library page.
const $ = id => document.getElementById(id);
const isWeb = text => {
  try {
    return /^https?:$/.test(new URL(text).protocol);
  } catch {
    return false;
  }
};
const plural = (n, one, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;
const formatBytes = n => n < 1024 ? `${n} B` : n < 1048576 ? `${(n / 1024).toFixed(1)} KB` : `${(n / 1048576).toFixed(1)} MB`;
const short = id => id.slice(0, 8);
const element = (tag, props = {}, ...kids) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...kids.filter(kid => kid != null));
  return node;
};
const svg = path => {
  const node = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
  node.setAttribute('viewBox', '0 0 24 24');
  node.setAttribute('aria-hidden', 'true');
  node.innerHTML = path;
  return node;
};

// Only pages served by `yandex --serve` carry a token. Opened from disk, or
// with the server stopped, server-only controls never appear.
const serverToken = document.querySelector('meta[name="yandex-server"]')?.content;

// Paths are relative, so a gallery at /g/<name>/ reaches its own API.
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

// Browser storage that may be unavailable (private modes, some file:// pages).
const stored = {
  get(key, area = localStorage) {
    try {
      return JSON.parse(area.getItem(key) || 'null');
    } catch {
      return null;
    }
  },
  set(key, value, area = localStorage) {
    try {
      area.setItem(key, JSON.stringify(value));
    } catch {
      // Remembering is optional.
    }
  },
};

function wholeNumber(input, label) {
  const value = Number(input.value);
  const [min, max] = [Number(input.min), Number(input.max)];
  if (!Number.isInteger(value) || value < min || value > max) {
    throw new Error(`${label} must be a whole number from ${min} to ${max.toLocaleString()}.`);
  }
  return value;
}

// How a background search is described, on the gallery and the library page.
// Returns { title, detail, progress?, stopping?, challenge?, paused?, retry? }.
function describeJob(job) {
  const found = job.saved + job.review;
  const search = job.kind === 'search';
  const extras = [
    job.linked && `${job.linked.toLocaleString()} already in the archive`,
    job.duplicates && plural(job.duplicates, 'duplicate'),
    job.unavailable && `${job.unavailable.toLocaleString()} unavailable`,
  ].filter(Boolean).join(' · ');
  const progress = Math.min(1, job.attempt / job.limit);
  const kept = found ? ` ${plural(found, 'new image')} so far are kept.` : '';
  switch (job.state) {
    case 'queued':
      return {
        title: search ? `Queued · “${job.query}”` : 'Similar search queued',
        detail: job.position > 1
          ? `${job.position - 1} ${job.position === 2 ? 'search' : 'searches'} ahead · starts automatically`
          : 'Starts automatically when the current search ends.',
        progress: 0,
      };
    case 'verifying':
      if (job.stopping) {
        return { title: 'Stopping…', detail: 'Saving what was found so far.', progress, stopping: true };
      }
      return {
        title: job.verifications > 1 ? 'Yandex still wants a CAPTCHA' : 'Paused · Yandex wants a CAPTCHA',
        detail: job.verifications > 1
          ? 'Solve the new CAPTCHA, or wait a few minutes, then press Continue.'
          : `Open the CAPTCHA, solve it in your browser, then press Continue.${kept}`,
        progress,
        challenge: job.challenge,
        paused: true,
      };
    case 'running':
      if (job.stopping) {
        return { title: 'Stopping…', detail: 'Finishing the current download, then saving.', progress, stopping: true };
      }
      return {
        title: search ? `Archiving “${job.query}”…` : 'Finding similar images…',
        detail: `Page ${Math.max(job.page, 1)} of ${job.max_pages} · ${job.attempt} of ${job.limit} checked · ${found} new`,
        progress,
      };
    case 'failed':
      if (job.challenge) {
        return {
          title: 'Stopped by a CAPTCHA',
          detail: `Solve it in your browser, then try again. If Yandex keeps asking, wait a few minutes.${kept}`,
          challenge: job.challenge,
          retry: job.can_retry,
        };
      }
      return {
        title: search ? 'Search failed' : 'Similar search failed',
        detail: job.error || 'Unknown error.',
        retry: job.can_retry,
      };
    case 'stopped':
      if (!job.page && !job.attempt && !found) {
        return { title: 'Cancelled', detail: 'Removed from the queue before it started.' };
      }
      return { title: `Stopped · ${plural(found, 'new image')}`, detail: extras || 'Everything found so far is kept.' };
    default:
      return {
        title: search
          ? found ? `Gallery ready · ${plural(found, 'new image')}` : 'No images found'
          : found ? `Found ${plural(found, 'new similar image')}` : 'No new similar images',
        detail: extras || (found ? 'Added to the archive.' : 'Nothing new to add.'),
      };
  }
}
