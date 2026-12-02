// Searches started from `yandex --serve`, shared by the gallery and the library
// page. One place polls `api/jobs` and tells the page; the header's activity
// button shows what runs and waits, and opens a panel that lists every search
// across galleries, with Stop and Cancel. Searches never refuse each other:
// the server queues them and starts the next one when the current one ends.
// A search that meets a CAPTCHA pauses ("verifying"): solve it in the browser,
// then Continue repeats the blocked request.
const JOB_ACTIVE = new Set(['queued', 'running', 'verifying']);
const CLEARED_KEY = 'yandex-gallery:cleared-jobs';
const JOB_POLL = { active: 1000, idle: 5000, offline: 3000 };
const jobWatchers = [];
let jobList = [];
let jobsOffline = false;
let jobsTimer = 0;
let jobsRequest = null;
let activity = null;
// CAPTCHA links opened from this page, so Continue becomes the next step.
const openedChallenges = new Set();
const pageTitle = document.title;

const isActiveJob = job => JOB_ACTIVE.has(job.state);
const galleryHref = name => `/g/${encodeURIComponent(name)}/`;
const isHere = name => decodeURIComponent(location.pathname) === `/g/${name}/`;

// Call `listener(jobs, offline)` after every poll, and start polling.
function watchJobs(listener) {
  jobWatchers.push(listener);
  if (!activity) activity = buildActivity();
  return refreshJobs();
}

// Poll now; repeated calls while a request is in flight share it.
function refreshJobs() {
  clearTimeout(jobsTimer);
  jobsRequest ??= (async () => {
    try {
      jobList = await api('api/jobs');
      jobsOffline = false;
    } catch {
      jobsOffline = true;
    }
    renderActivity();
    await Promise.allSettled(jobWatchers.map(listener => listener(jobList, jobsOffline)));
    jobsRequest = null;
    const delay = jobsOffline ? JOB_POLL.offline : jobList.some(isActiveJob) ? JOB_POLL.active : JOB_POLL.idle;
    jobsTimer = setTimeout(refreshJobs, delay);
  })();
  return jobsRequest;
}

// Stop a running search after its current download, or cancel a queued one.
async function stopJob(id) {
  const job = jobList.find(item => item.id === id);
  if (job) {
    job.stopping = job.state === 'running' || job.state === 'verifying';
    if (job.state === 'queued') job.state = 'stopped';
    renderActivity();
  }
  await api('api/job/stop', { id }).catch(() => {});
  return refreshJobs();
}

// Continue a search paused at a CAPTCHA: the server repeats the blocked request.
async function continueJob(id) {
  const job = jobList.find(item => item.id === id);
  if (job) {
    job.state = 'running';
    renderActivity();
  }
  await api('api/job/continue', { id }).catch(() => {});
  return refreshJobs();
}

// Queue a failed search again with the same settings.
async function retryJob(id) {
  try {
    await api('api/job/retry', { id });
  } catch (error) {
    alert(error.message || String(error));
  }
  return refreshJobs();
}

// The buttons for a search, shared by the job card, the panel, and the
// library page: Open CAPTCHA → Continue while paused, Try again after a
// failure, Stop or Cancel while active. `done(job)` runs after a click.
function jobActions(job, done = () => {}) {
  const { stopping, challenge, paused, retry } = describeJob(job);
  const actions = [];
  const button = (text, title, onClick, accent = false) => {
    const node = element('button', {
      type: 'button', className: accent ? 'chip chip-accent' : 'chip', textContent: text, title,
    });
    node.dataset.jobAction = `${job.id}:${text}`;
    node.addEventListener('click', () => {
      node.disabled = true;
      Promise.resolve(onClick()).finally(() => done(job));
    });
    return node;
  };
  if (challenge && !stopping) {
    const opened = openedChallenges.has(challenge);
    const link = element('a', {
      className: paused && !opened ? 'chip chip-accent' : 'chip',
      href: challenge, target: '_blank', rel: 'noopener noreferrer',
      textContent: 'Open CAPTCHA', title: 'Solve it in a new tab, then come back here',
    });
    link.dataset.jobAction = `${job.id}:captcha`;
    link.addEventListener('click', () => {
      openedChallenges.add(challenge);
      renderActivity();
      done(job);
    });
    actions.push(link);
    if (paused) {
      actions.push(button('Continue', 'Repeat the blocked request now that the CAPTCHA is solved',
        () => continueJob(job.id), opened));
    }
  }
  if (retry) actions.push(button('Try again', 'Start this search again with the same settings', () => retryJob(job.id), !challenge));
  if (isActiveJob(job)) {
    const queued = job.state === 'queued';
    const stop = button(stopping ? 'Stopping…' : queued ? 'Cancel' : 'Stop',
      queued ? 'Remove from the queue' : 'Stop and keep what was found so far', () => stopJob(job.id));
    stop.disabled = Boolean(stopping);
    actions.push(stop);
  }
  return actions;
}

function buildActivity() {
  const tools = document.querySelector('.topbar-tools');
  const icon = element('span', { className: 'activity-icon' });
  const label = element('span', { className: 'activity-label' });
  const count = element('span', { className: 'activity-count' });
  const button = element('button', {
    type: 'button', className: 'activity-button', hidden: true, title: 'Searches',
  }, icon, label, count);
  const list = element('div', { className: 'activity-list' });
  const note = element('p', { className: 'activity-note muted', textContent: 'One search runs at a time. New searches wait in line and start automatically.' });
  const clear = element('button', { type: 'button', className: 'activity-clear', textContent: 'Clear finished', title: 'Hide finished searches from this list' });
  clear.addEventListener('click', () => {
    stored.set(CLEARED_KEY, Math.max(0, ...jobList.filter(job => !isActiveJob(job)).map(job => job.id)), sessionStorage);
    renderActivity();
  });
  const panel = element('div', { id: 'activity-panel', className: 'activity-panel', hidden: true },
    element('div', { className: 'activity-head' },
      element('div', { className: 'activity-head-row' }, element('strong', { textContent: 'Searches' }), clear), note),
    list);
  panel.setAttribute('role', 'dialog');
  panel.setAttribute('aria-label', 'Searches');
  button.setAttribute('aria-controls', panel.id);
  button.setAttribute('aria-expanded', 'false');
  const root = element('div', { className: 'activity' }, button, panel);
  tools.prepend(root);

  const open = show => {
    panel.hidden = !show;
    button.setAttribute('aria-expanded', String(show));
    if (show) renderActivity();
  };
  button.addEventListener('click', () => open(panel.hidden));
  document.addEventListener('pointerdown', event => {
    if (!panel.hidden && !root.contains(event.target)) open(false);
  });
  root.addEventListener('keydown', event => {
    if (event.key === 'Escape' && !panel.hidden) {
      event.stopPropagation();
      open(false);
      button.focus();
    }
  });
  return { button, icon, label, count, panel, list, clear };
}

const SPINNER = '<circle cx="12" cy="12" r="8" opacity=".25"/><path d="M20 12a8 8 0 0 0-8-8"/>';
const CHECK = '<circle cx="12" cy="12" r="8.5"/><path d="m8.5 12.2 2.4 2.4 4.6-5"/>';
const ALERT = '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5v5.5M12 16.3v.1"/>';
const PAUSE = '<circle cx="12" cy="12" r="8.5"/><path d="M10 9v6M14 9v6"/>';

const clearedUpTo = () => stored.get(CLEARED_KEY, sessionStorage) || 0;

function renderActivity() {
  if (!activity) return;
  const { button, icon, label, count, panel, list, clear } = activity;
  const running = jobList.find(job => job.state === 'running' || job.state === 'verifying');
  const paused = running?.state === 'verifying' && !running.stopping;
  const queued = jobList.filter(job => job.state === 'queued').length;
  button.hidden = !jobList.length && !jobsOffline;
  const failed = !running && jobList.at(-1)?.state === 'failed';
  const state = jobsOffline ? 'offline' : paused ? 'verifying' : running ? 'running' : failed ? 'failed' : 'idle';
  button.dataset.state = state;
  icon.replaceChildren(svg(state === 'running' ? SPINNER : state === 'verifying' ? PAUSE : state === 'idle' ? CHECK : ALERT));
  label.textContent = jobsOffline ? 'Reconnecting…'
    : paused ? 'CAPTCHA'
    : running ? (running.stopping ? 'Stopping…' : 'Searching')
    : queued ? 'Waiting' : 'Searches';
  count.textContent = queued ? `+${queued}` : '';
  count.hidden = !queued;
  button.title = jobsOffline
    ? 'Lost contact with yandex --serve. Retrying…'
    : [running && describeJob(running).title, queued && `${queued} queued`].filter(Boolean).join(' · ') || 'Recent searches';
  // A paused search needs the user: say so in the tab title too.
  document.title = paused ? `CAPTCHA · ${pageTitle}` : pageTitle;
  if (panel.hidden) return;

  const cleared = clearedUpTo();
  const visible = jobList.filter(job => isActiveJob(job) || job.id > cleared);
  const groups = [
    ['Now', visible.filter(job => job.state === 'running' || job.state === 'verifying')],
    ['Up next', visible.filter(job => job.state === 'queued').sort((a, b) => a.position - b.position)],
    ['Recent', visible.filter(job => !isActiveJob(job)).sort((a, b) => b.id - a.id)],
  ].filter(([, jobs]) => jobs.length);
  clear.hidden = !visible.some(job => !isActiveJob(job));
  const focused = document.activeElement?.dataset?.jobAction;
  list.replaceChildren(...groups.map(([name, jobs]) => element('section', { className: 'activity-group' },
    element('h3', { className: 'activity-group-title', textContent: jobs.length > 1 ? `${name} · ${jobs.length}` : name }),
    element('ol', {}, ...jobs.map(activityItem)))));
  if (!groups.length) {
    list.append(element('p', { className: 'activity-empty muted', textContent: jobList.length ? 'No searches to show.' : 'No searches yet.' }));
  }
  if (focused) list.querySelector(`[data-job-action="${CSS.escape(focused)}"]`)?.focus();
}

function activityItem(job) {
  const { title, detail, progress, stopping } = describeJob(job);
  const where = isHere(job.gallery)
    ? element('span', { textContent: 'This gallery' })
    : element('a', { href: galleryHref(job.gallery), textContent: job.gallery === '~' ? 'This folder' : job.gallery });
  const text = element('div', { className: 'activity-text' },
    element('span', { className: 'activity-title', textContent: title, title }),
    element('span', { className: 'activity-where muted' }, where),
    element('span', { className: 'activity-detail muted', textContent: detail, title: detail }));
  if (job.state === 'running' || job.state === 'verifying') {
    const fill = element('span');
    fill.style.width = `${(progress || 0) * 100}%`;
    text.append(element('div', { className: 'bar' }, fill));
  }
  const dot = element('span', { className: 'activity-dot' });
  dot.setAttribute('aria-hidden', 'true');
  const actions = jobActions(job);
  const item = element('li', { className: 'activity-item' }, dot, text,
    actions.length ? element('div', { className: 'activity-actions' }, ...actions) : null);
  item.dataset.state = stopping ? 'stopping' : job.state;
  return item;
}
