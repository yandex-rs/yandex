// Progress of the background search, polled while it runs. New results are
// merged into the page as they arrive, so they can be browsed right away.
const DISMISSED_KEY = 'yandex-gallery:dismissed-job';
const DATA_INTERVAL = 2500;
let jobTimer = 0;
let shownJob = null;
let mergedCount = -1;
let mergedAt = 0;

const dismissed = job => stored.get(DISMISSED_KEY, sessionStorage) === job.id;

function showJob(job) {
  if (job && job.gallery !== galleryName) job = null;
  shownJob = job;
  if (!job || (job.state !== 'running' && dismissed(job))) {
    jobCard.hidden = true;
    return;
  }
  const { title, detail, progress, stopping, challenge } = describeJob(job);
  const running = job.state === 'running';
  const seed = byId.get(job.seed);
  const thumb = $('job-thumb');
  thumb.hidden = !seed;
  if (seed && thumb.getAttribute('src') !== seed.path) thumb.src = seed.path;
  $('job-title').textContent = title;
  $('job-detail').textContent = detail;
  $('job-detail').title = detail;
  $('job-fill').style.width = `${(progress || 0) * 100}%`;
  const link = $('job-link');
  link.hidden = !challenge;
  if (challenge) link.href = challenge;
  // "Show" opens the seed's similar images, including results still arriving.
  $('job-show').hidden = job.kind === 'search' || !(seed && children(seed).length);
  const stop = $('job-stop');
  stop.hidden = !running;
  stop.disabled = Boolean(stopping);
  stop.textContent = stopping ? 'Stopping…' : 'Stop';
  $('job-dismiss').hidden = running;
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

async function pollJob() {
  clearTimeout(jobTimer);
  try {
    let job = await api('api/job');
    if (job && job.gallery !== galleryName) job = null;
    const running = job?.state === 'running';
    const count = job ? job.saved + job.review + job.linked + job.duplicates : 0;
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
  if (!shownJob) return;
  // Show the stop right away; the server finishes the current download first.
  showJob({ ...shownJob, stopping: true });
  await api('api/job/stop', {}).catch(() => {});
  pollJob();
});
$('job-show').addEventListener('click', () => {
  const job = shownJob;
  const seed = job && byId.get(job.seed);
  const related = seed ? children(seed) : [];
  if (!related.length) return;
  if (job.state !== 'running') stored.set(DISMISSED_KEY, job.id, sessionStorage);
  if (levels.length > 1 && level().parent === seed) return;
  navigate({ image: related[0].id, via: [seed.id] }, { push: true });
  if (job.state !== 'running') jobCard.hidden = true;
});
$('job-dismiss').addEventListener('click', () => {
  if (shownJob) stored.set(DISMISSED_KEY, shownJob.id, sessionStorage);
  jobCard.hidden = true;
});
