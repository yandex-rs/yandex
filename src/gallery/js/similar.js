// The "Find similar images" dialog. Opened from the viewer's button, the info
// panel, or ↓ on an image that has no similar images yet.
const SIMILAR_SETTINGS = 'yandex-gallery:similar-settings';
let similarTarget = null;

function openSimilarDialog(item) {
  if (!serverReady || !item?.command) return;
  similarTarget = item;
  const saved = stored.get(SIMILAR_SETTINGS);
  similarPages.value = saved?.max_pages || serverDefaults.max_pages;
  similarLimit.value = saved?.limit || serverDefaults.limit;
  $('similar-preview').src = item.path;
  similarError.hidden = true;
  similarDialog.showModal();
  similarPages.focus();
  similarPages.select();
}

similarForm.addEventListener('submit', async event => {
  event.preventDefault();
  similarError.hidden = true;
  try {
    const settings = {
      max_pages: wholeNumber(similarPages, 'Result pages'),
      limit: wholeNumber(similarLimit, 'New images'),
    };
    stored.set(SIMILAR_SETTINGS, settings);
    const job = await api('api/similar', { id: similarTarget.id, ...settings });
    similarDialog.close();
    showJob(job);
    refreshJobs();
  } catch (error) {
    similarError.textContent = error.message || String(error);
    similarError.hidden = false;
  }
});
similarForm.addEventListener('input', () => {
  similarError.hidden = true;
});
$('similar-cancel').addEventListener('click', () => similarDialog.close());
similarDialog.addEventListener('click', event => {
  if (event.target === similarDialog) similarDialog.close();
});
find.addEventListener('click', () => openSimilarDialog(current()));
