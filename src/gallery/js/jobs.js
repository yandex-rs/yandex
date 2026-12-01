// This gallery's searches, from the shared job watcher in activity.js. The card
// shows the running search here, else the next queued one, else the latest.
// New results are merged into the page as they arrive, so they can be browsed
// right away.
const DISMISSED_KEY = 'yandex-gallery:dismissed-job';
const DATA_INTERVAL = 2500;
let shownJob = null;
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
  if (!job || (!isActiveJob(job) && dismissed(job))) {
    jobCard.hidden = true;
    return;
  }
  const { title, detail, progress, stopping, challenge } = describeJob(job);
  const queued = job.state === 'queued';
  const seed = byId.get(job.seed);
  const thumb = $('job-thumb');
  thumb.hidden = !seed;
  if (seed && thumb.getAttribute('src') !== seed.path) thumb.src = seed.path;
  $('job-title').textContent = title;
  const more = waiting ? ` · ${waiting} more queued here` : '';
  $('job-detail').textContent = detail + more;
  $('job-detail').title = detail + more;
  $('job-fill').style.width = `${(progress || 0) * 100}%`;
  const link = $('job-link');
  link.hidden = !challenge;
  if (challenge) link.href = challenge;
  // "Show" opens the seed's similar images, including results still arriving.
  $('job-show').hidden = job.kind === 'search' || !(seed && children(seed).length);
  const stop = $('job-stop');
  stop.hidden = !isActiveJob(job);
  stop.disabled = Boolean(stopping);
  stop.textContent = stopping ? 'Stopping…' : queued ? 'Cancel' : 'Stop';
  stop.title = queued ? 'Remove from the queue' : 'Stop after the current download';
  $('job-dismiss').hidden = isActiveJob(job);
  jobCard.dataset.state = stopping ? 'stopping' : job.state;
  jobCard.hidden = false;
}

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

$('job-stop').addEventListener('click', () => {
  if (!shownJob) return;
  // Show the stop right away; the server finishes the current download first.
  showJob({ ...shownJob, stopping: shownJob.state === 'running' });
  stopJob(shownJob.id);
});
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
