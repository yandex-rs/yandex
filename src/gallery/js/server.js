// Connection to `yandex --serve`. Server-only controls appear once the
// status request succeeds; `serverToken` and `api` live in util.js.
let serverReady = false;
let serverDefaults = { max_pages: 2, limit: 100 };
// The served folder name of this gallery; jobs for other galleries are ignored.
let galleryName = null;

if (serverToken && /^https?:$/.test(location.protocol)) {
  api('api/status').then(status => {
    serverReady = true;
    serverDefaults = { max_pages: status.max_pages || 2, limit: status.limit || 100 };
    galleryName = status.gallery ?? null;
    $('library-link').hidden = false;
    manageGroup.hidden = false;
    // Uploads go into this gallery; open the picture while its results arrive.
    enableUpload({
      button: $('upload'),
      endpoint: 'api/uploads',
      newGallery: false,
      maxBytes: status.max_upload,
      defaults: () => serverDefaults,
      onStarted: async job => {
        await refreshData();
        navigate({ image: job.seed, via: [] }, { push: !viewer.open });
        showJob(job);
        pollJob();
      },
    });
    if (levels.length) render();
    pollJob();
  }, () => {});
}
