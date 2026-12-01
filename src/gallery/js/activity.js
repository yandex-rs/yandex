// Searches started from `yandex --serve`, shared by the gallery and the library
// page. One place polls `api/jobs` and tells the page; the header's activity
// button shows what runs and waits, and opens a panel that lists every search
// across galleries, with Stop and Cancel. Searches never refuse each other:
// the server queues them and starts the next one when the current one ends.
const JOB_ACTIVE = new Set(['queued', 'running']);
const JOB_POLL = { active: 1000, idle: 5000, offline: 3000 };
const jobWatchers = [];
let jobList = [];
let jobsOffline = false;
let jobsTimer = 0;
let jobsRequest = null;
let activity = null;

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
    job.stopping = job.state === 'running';
    if (job.state === 'queued') job.state = 'stopped';
    renderActivity();
  }
  await api('api/job/stop', { id }).catch(() => {});
  return refreshJobs();
}

function buildActivity() {
  const tools = document.querySelector('.topbar-tools');
  const icon = element('span', { className: 'activity-icon' });
  const label = element('span', { className: 'activity-label' });
  const count = element('span', { className: 'activity-count' });
  const button = element('button', {
    type: 'button', className: 'activity-button', hidden: true, title: 'Searches',
  }, icon, label, count);
  const list = element('ol', { className: 'activity-list' });
  const note = element('p', { className: 'activity-note muted', textContent: 'One search runs at a time. New searches wait in line and start automatically.' });
  const panel = element('div', { id: 'activity-panel', className: 'activity-panel', hidden: true },
    element('div', { className: 'activity-head' }, element('strong', { textContent: 'Searches' }), note),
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
  return { button, icon, label, count, panel, list };
}

const SPINNER = '<circle cx="12" cy="12" r="8" opacity=".25"/><path d="M20 12a8 8 0 0 0-8-8"/>';
const CHECK = '<circle cx="12" cy="12" r="8.5"/><path d="m8.5 12.2 2.4 2.4 4.6-5"/>';
const ALERT = '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5v5.5M12 16.3v.1"/>';

function renderActivity() {
  if (!activity) return;
  const { button, icon, label, count, panel, list } = activity;
  const running = jobList.find(job => job.state === 'running');
  const queued = jobList.filter(job => job.state === 'queued').length;
  button.hidden = !jobList.length && !jobsOffline;
  const failed = !running && jobList.at(-1)?.state === 'failed';
  button.dataset.state = jobsOffline ? 'offline' : running ? 'running' : failed ? 'failed' : 'idle';
  icon.replaceChildren(svg(running && !jobsOffline ? SPINNER : jobsOffline || failed ? ALERT : CHECK));
  label.textContent = jobsOffline ? 'Reconnecting…'
    : running ? (running.stopping ? 'Stopping…' : 'Searching')
    : queued ? 'Waiting' : 'Searches';
  count.textContent = queued ? `+${queued}` : '';
  count.hidden = !queued;
  button.title = jobsOffline
    ? 'Lost contact with yandex --serve. Retrying…'
    : [running && describeJob(running).title, queued && `${queued} queued`].filter(Boolean).join(' · ') || 'Recent searches';
  if (panel.hidden) return;

  // Running first, then the queue in order, then the newest finished ones.
  const order = job => job.state === 'running' ? -1e9 : job.state === 'queued' ? job.position - 1e6 : -job.id;
  const focused = document.activeElement?.dataset?.jobAction;
  list.replaceChildren(...[...jobList].sort((a, b) => order(a) - order(b)).map(activityItem));
  if (!jobList.length) list.append(element('li', { className: 'activity-empty muted', textContent: 'No searches yet.' }));
  if (focused) list.querySelector(`[data-job-action="${focused}"]`)?.focus();
}

function activityItem(job) {
  const { title, detail, progress, stopping, challenge } = describeJob(job);
  const where = isHere(job.gallery)
    ? element('span', { textContent: 'This gallery' })
    : element('a', { href: galleryHref(job.gallery), textContent: job.gallery === '~' ? 'This folder' : job.gallery });
  const text = element('div', { className: 'activity-text' },
    element('span', { className: 'activity-title', textContent: title, title }),
    element('span', { className: 'activity-where muted' }, where, ` · ${detail}`));
  if (job.state === 'running') {
    const fill = element('span');
    fill.style.width = `${(progress || 0) * 100}%`;
    text.append(element('div', { className: 'bar' }, fill));
  }
  const dot = element('span', { className: 'activity-dot' });
  dot.setAttribute('aria-hidden', 'true');
  const item = element('li', { className: 'activity-item' }, dot, text);
  item.dataset.state = stopping ? 'stopping' : job.state;
  if (isActiveJob(job)) {
    const queued = job.state === 'queued';
    const action = element('button', {
      type: 'button', className: 'chip',
      textContent: stopping ? 'Stopping…' : queued ? 'Cancel' : 'Stop',
      disabled: Boolean(stopping),
      title: queued ? 'Remove from the queue' : 'Stop after the current download',
    });
    action.dataset.jobAction = String(job.id);
    action.addEventListener('click', () => stopJob(job.id));
    item.append(action);
  } else if (challenge) {
    item.append(element('a', { className: 'chip', href: challenge, target: '_blank', rel: 'noopener noreferrer', textContent: 'Open CAPTCHA' }));
  }
  return item;
}
