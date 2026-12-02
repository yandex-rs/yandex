// This gallery's searches, from the shared job watcher in activity.js. The card
// shows the running search here, else the next queued one, else the latest.
// New results are merged into the page as they arrive, so they can be browsed
// right away.
const DISMISSED_KEY = 'yandex-gallery:dismissed-job';
const DATA_INTERVAL = 2500;
let shownJob = null;
let shownWaiting = 0;
let merged = { id: 0, state: '', count: -1 };
let mergedAt = 0;

const dismissed = job => stored.get(DISMISSED_KEY, sessionStorage) === job.id;

function pickJob(jobs) {
  const mine = jobs.filter(job => job.gallery === galleryName);
  return mine.find(job => job.state === 'running')
    || mine.find(job => job.state === 'queued')
    || mine.at(-1)
    || null;
}

function showJob(job, waiting = 0) {
  if (job && job.gallery !== galleryName) job = null;
  shownJob = job;
  shownWaiting = waiting;
  if (!job || (!isActiveJob(job) && dismissed(job))) {
    jobCard.hidden = true;
    return;
  }
  const { title, detail, progress, stopping } = describeJob(job);
  const seed = byId.get(job.seed);
  const thumb = $('job-thumb');
  thumb.hidden = !seed;
  if (seed && thumb.getAttribute('src') !== seed.path) thumb.src = seed.path;
  const state = stopping ? 'stopping' : job.state;
  const icon = $('job-icon');
  icon.hidden = Boolean(seed);
  if (icon.dataset.state !== state) {
    icon.dataset.state = state;
    icon.replaceChildren(svg(JOB_ICONS[state] || JOB_ICONS.done));
  }
  $('job-title').textContent = title;
  const more = waiting ? ` · ${waiting} more queued here` : '';
  $('job-detail').textContent = detail + more;
  $('job-detail').title = detail + more;
  $('job-fill').style.width = `${(progress || 0) * 100}%`;
  // Still loading the first results page: the bar shows activity, not progress.
  jobCard.classList.toggle('job-starting', job.state === 'running' && !job.attempt);
  // "Show results" opens the seed's similar images, including ones still arriving.
  const found = seed ? children(seed).length : 0;
  const show = $('job-show');
  show.hidden = job.kind === 'search' || !found;
  show.textContent = found ? `Show ${found.toLocaleString()}` : 'Show results';
  // Rebuild the buttons only when they change, so focus and clicks survive polls.
  const key = [job.id, state, job.challenge, job.can_retry, job.verifications, jobCaptchaOpened(job)].join('|');
  const buttons = $('job-buttons');
  if (buttons.dataset.key !== key) {
    const focused = document.activeElement?.dataset?.jobAction;
    buttons.dataset.key = key;
    buttons.replaceChildren(...jobActions(job, () => shownJob && showJob(shownJob, shownWaiting)));
    if (focused) buttons.querySelector(`[data-job-action="${CSS.escape(focused)}"]`)?.focus();
  }
  $('job-dismiss').hidden = isActiveJob(job);
  jobCard.dataset.state = state;
  jobCard.hidden = false;
}

const jobCaptchaOpened = job => Boolean(job.challenge && openedChallenges.has(job.challenge));
const JOB_ICONS = {
  queued: '<circle cx="12" cy="12" r="8.5"/><path d="M12 7.5V12l3 2"/>',
  running: SPINNER,
  stopping: SPINNER,
  verifying: PAUSE,
  failed: ALERT,
  stopped: '<circle cx="12" cy="12" r="8.5"/><path d="M9.5 9.5h5v5h-5z"/>',
  done: CHECK,
};

async function refreshData() {
  mergeData(await api('api/data'));
  mergedAt = Date.now();
  refreshHeader();
  refreshGrid(shown);
  if (viewer.open) applyRoute();
}

// Called by the watcher after every poll.
async function onJobs(jobs, offline) {
  if (offline) {
    if (shownJob && isActiveJob(shownJob)) $('job-detail').textContent = 'Lost contact with yandex --serve. Retrying…';
    return;
  }
  const job = pickJob(jobs);
  if (job) {
    // Merge new results while a search runs, at most every few seconds, and
    // once more when its state changes (a queued upload is stored as it starts).
    const count = job.saved + job.review + job.linked + job.duplicates;
    const same = merged.id === job.id && merged.state === job.state;
    const changed = !same || merged.count !== count;
    const throttled = same && job.state === 'running' && Date.now() - mergedAt < DATA_INTERVAL;
    if (job.state !== 'queued' && changed && !throttled) {
      merged = { id: job.id, state: job.state, count };
      await refreshData().catch(() => {});
    }
  }
  const waiting = jobs.filter(item => item.gallery === galleryName && item.state === 'queued' && item !== job).length;
  showJob(job, waiting);
}

$('job-show').addEventListener('click', () => {
  const job = shownJob;
  const seed = job && byId.get(job.seed);
  const related = seed ? children(seed) : [];
  if (!related.length) return;
  if (!isActiveJob(job)) stored.set(DISMISSED_KEY, job.id, sessionStorage);
  if (levels.length > 1 && level().parent === seed) return;
  navigate({ image: related[0].id, via: [seed.id] }, { push: true });
  if (!isActiveJob(job)) jobCard.hidden = true;
});
$('job-dismiss').addEventListener('click', () => {
  if (shownJob) stored.set(DISMISSED_KEY, shownJob.id, sessionStorage);
  jobCard.hidden = true;
});
