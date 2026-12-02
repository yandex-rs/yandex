// "Search by image": pick, drop, or paste a picture, or give a picture's web
// address, and find similar images. The library page puts it in a new gallery; a gallery
// adds it to itself. The dialog is built here so both pages share it.
const UPLOAD_TYPES = ['image/jpeg', 'image/png', 'image/gif', 'image/webp', 'image/bmp'];
const UPLOAD_SETTINGS = 'yandex-gallery:upload-settings';
const PASTE_KEY = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? '⌘V' : 'Ctrl+V';
const DROP_HINT = `Drop, paste (${PASTE_KEY}), or click to choose a picture`;
let upload = null;

// The first picture on the clipboard, as a file with a useful name. Screenshots
// and copied images arrive as "image.png"; name them after the moment instead.
function pastedPicture(clipboard) {
  const file = [...(clipboard?.files || [])].find(file => file.type.startsWith('image/'))
    || [...(clipboard?.items || [])].find(item => item.kind === 'file' && item.type.startsWith('image/'))?.getAsFile();
  if (!file) return null;
  if (file.name && file.name !== 'image.png' && file.name !== 'image') return file;
  const now = new Date();
  const pad = n => String(n).padStart(2, '0');
  const stamp = `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())} `
    + `${pad(now.getHours())}.${pad(now.getMinutes())}.${pad(now.getSeconds())}`;
  const ext = (file.type.split('/')[1] || 'png').replace('jpeg', 'jpg');
  return new File([file], `Pasted ${stamp}.${ext}`, { type: file.type, lastModified: Date.now() });
}

const isTextField = target => target instanceof HTMLElement
  && (target.isContentEditable || target.matches('textarea, input:not([type=file]):not([type=button]):not([type=submit])'));

// Show the upload button and accept dropped pictures. `options`:
// { button, endpoint, newGallery, maxBytes, defaults(), onStarted(job) }.
function enableUpload(options) {
  if (upload) return;
  upload = { options, file: null, preview: null, dialog: buildUploadDialog(options.newGallery) };
  options.button.hidden = false;
  options.button.addEventListener('click', () => openUpload());
  const hasFiles = event => [...(event.dataTransfer?.types || [])].includes('Files');
  document.addEventListener('dragover', event => {
    if (hasFiles(event)) event.preventDefault();
  });
  document.addEventListener('drop', event => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    openUpload(event.dataTransfer.files[0]);
  });
  // Paste a picture anywhere to search by it; inside the dialog it replaces
  // the chosen one. Text pastes into fields are left alone.
  document.addEventListener('paste', event => {
    const { dialog } = upload.dialog;
    const blocked = [...document.querySelectorAll('dialog[open]')].some(open => open !== dialog);
    if (blocked) return;
    const file = pastedPicture(event.clipboardData);
    if (file) {
      event.preventDefault();
      openUpload(file);
      return;
    }
    if (!dialog.open || isTextField(event.target)) return;
    const text = event.clipboardData?.getData('text/plain').trim() || '';
    event.preventDefault();
    if (/^https?:\/\/\S+$/i.test(text)) {
      clearFile();
      upload.dialog.address.value = text;
      upload.dialog.address.focus();
      updateSubmit();
    } else {
      showUploadError('The clipboard has no picture. Copy an image or its web address, then paste again.');
    }
  });
}

function buildUploadDialog(newGallery) {
  const input = element('input', { type: 'file', accept: UPLOAD_TYPES.join(','), hidden: true });
  const picture = element('img', { alt: '', hidden: true });
  const icon = element('span', { className: 'drop-icon' },
    svg('<path d="M4 16l4.6-4.6a2 2 0 0 1 2.8 0L16 16m-2-2 1.6-1.6a2 2 0 0 1 2.8 0L20 14M4 6a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2zm10.5 2.5h.01"/>'));
  const hint = element('span', { className: 'drop-hint', textContent: DROP_HINT });
  const details = element('span', { className: 'drop-details', hidden: true });
  const remove = element('button', {
    type: 'button', className: 'drop-remove', title: 'Remove the picture', hidden: true,
  }, svg('<path d="M6 6l12 12M18 6 6 18"/>'));
  remove.setAttribute('aria-label', 'Remove the picture');
  const drop = element('label', { className: 'drop', tabIndex: 0 }, input, icon, picture, hint, details, remove);
  drop.setAttribute('aria-label', DROP_HINT);
  const field = (label, props) => {
    const control = element('input', props);
    return [element('label', { className: props.type === 'number' ? 'field' : 'field field-wide' },
      element('span', { textContent: label }), control), control];
  };
  const [addressField, address] = field('Or the picture’s web address', { type: 'url', placeholder: 'https://…', autocomplete: 'off', spellcheck: false, inputmode: 'url' });
  const [nameField, name] = field('Folder name (optional)', { type: 'text', placeholder: 'Made from the file name', autocomplete: 'off', spellcheck: false });
  const [pagesField, pages] = field('Result pages', { type: 'number', min: 1, max: 1000, step: 1, inputmode: 'numeric' });
  const [limitField, limit] = field('Images, at most', { type: 'number', min: 1, max: 100000, step: 1, inputmode: 'numeric' });
  const error = element('p', { className: 'form-error', role: 'alert', hidden: true });
  const cancel = element('button', { type: 'button', className: 'chip', textContent: 'Cancel' });
  const submit = element('button', { type: 'submit', className: 'chip chip-accent', textContent: 'Upload and search' });
  const form = element('form', { noValidate: true },
    element('div', {},
      element('h2', { id: 'upload-title', textContent: 'Search by image' }),
      element('p', {
        className: 'muted',
        textContent: newGallery
          ? 'Upload a picture to find similar images. They go into a new gallery.'
          : 'Upload a picture to find similar images. It is added to this gallery with its results.',
      })),
    drop, addressField, newGallery ? nameField : null, pagesField, limitField, error,
    element('div', { className: 'sheet-actions' }, cancel, submit));
  const dialog = element('dialog', { className: 'sheet' }, form);
  dialog.setAttribute('aria-labelledby', 'upload-title');
  document.body.append(dialog);

  input.addEventListener('change', () => chooseFile(input.files[0]));
  // The file input is hidden, so the drop zone itself takes the keyboard.
  drop.addEventListener('keydown', event => {
    if (event.target !== drop || (event.key !== 'Enter' && event.key !== ' ')) return;
    event.preventDefault();
    input.click();
  });
  remove.addEventListener('click', event => {
    event.preventDefault();
    clearFile();
    drop.focus();
  });
  picture.addEventListener('load', () => {
    if (!upload.file) return;
    const size = `${picture.naturalWidth.toLocaleString()} × ${picture.naturalHeight.toLocaleString()}`;
    details.textContent = `${size} · ${formatBytes(upload.file.size)}`;
  });
  drop.addEventListener('dragover', event => {
    event.preventDefault();
    drop.classList.add('dragging');
  });
  drop.addEventListener('dragleave', () => drop.classList.remove('dragging'));
  drop.addEventListener('drop', event => {
    event.preventDefault();
    event.stopPropagation();
    drop.classList.remove('dragging');
    chooseFile(event.dataTransfer.files[0]);
  });
  // An address and a chosen file are alternatives: typing one drops the other.
  address.addEventListener('input', () => {
    if (address.value.trim()) clearFile();
    updateSubmit();
  });
  form.addEventListener('input', () => {
    error.hidden = true;
  });
  cancel.addEventListener('click', () => dialog.close());
  dialog.addEventListener('click', event => {
    if (event.target === dialog) dialog.close();
  });
  dialog.addEventListener('close', () => {
    if (upload?.preview) URL.revokeObjectURL(upload.preview);
    upload.preview = null;
  });
  form.addEventListener('submit', event => {
    event.preventDefault();
    sendUpload();
  });
  return { dialog, drop, input, icon, picture, hint, details, remove, address, name, pages, limit, error, submit };
}

function showUploadError(message) {
  upload.dialog.error.textContent = message;
  upload.dialog.error.hidden = false;
}

// The submit button names what will happen: an upload or a download.
function updateSubmit() {
  const { address, submit } = upload.dialog;
  if (submit.disabled) return;
  submit.textContent = !upload.file && address.value.trim() ? 'Download and search' : 'Upload and search';
}

function clearFile() {
  const { drop, input, icon, picture, hint, details, remove } = upload.dialog;
  upload.file = null;
  input.value = '';
  picture.hidden = true;
  picture.removeAttribute('src');
  icon.hidden = false;
  hint.textContent = DROP_HINT;
  details.hidden = true;
  details.textContent = '';
  remove.hidden = true;
  drop.classList.remove('has-file');
  if (upload.preview) URL.revokeObjectURL(upload.preview);
  upload.preview = null;
  updateSubmit();
}

function chooseFile(file) {
  const { drop, icon, picture, hint, details, remove, error, address } = upload.dialog;
  error.hidden = true;
  if (!file) return;
  // Some systems report no type (often for WebP or BMP); trust the extension then.
  const supported = file.type
    ? UPLOAD_TYPES.includes(file.type)
    : /\.(jpe?g|png|gif|webp|bmp)$/i.test(file.name);
  if (!supported) {
    showUploadError('Choose a JPEG, PNG, GIF, WebP, or BMP picture.');
    return;
  }
  if (upload.options.maxBytes && file.size > upload.options.maxBytes) {
    showUploadError(`The picture is larger than ${formatBytes(upload.options.maxBytes)}.`);
    return;
  }
  address.value = '';
  upload.file = file;
  if (upload.preview) URL.revokeObjectURL(upload.preview);
  upload.preview = URL.createObjectURL(file);
  picture.src = upload.preview;
  picture.hidden = false;
  icon.hidden = true;
  hint.textContent = file.name;
  hint.title = file.name;
  details.textContent = formatBytes(file.size);
  details.hidden = false;
  remove.hidden = false;
  drop.classList.add('has-file');
  updateSubmit();
}

function openUpload(file) {
  if (!upload) return;
  const { dialog, address, name, pages, limit, error, submit } = upload.dialog;
  // Opening it again (a second paste) keeps what was typed; only the picture changes.
  if (dialog.open && file) {
    chooseFile(file);
    return;
  }
  const saved = stored.get(UPLOAD_SETTINGS);
  const defaults = upload.options.defaults();
  clearFile();
  address.value = '';
  name.value = '';
  pages.value = saved?.max_pages || defaults.max_pages;
  limit.value = saved?.limit || defaults.limit;
  error.hidden = true;
  submit.disabled = false;
  updateSubmit();
  if (!dialog.open) dialog.showModal();
  if (file) {
    chooseFile(file);
    submit.focus();
  } else upload.dialog.drop.focus();
}

async function sendUpload() {
  const { dialog, address, name, pages, limit, submit } = upload.dialog;
  try {
    const link = address.value.trim();
    if (!link && !upload.file) throw new Error('Choose a picture or enter its web address first.');
    if (link && !/^https?:\/\/\S+$/i.test(link)) {
      throw new Error('Enter a web address that starts with http:// or https://.');
    }
    const settings = {
      max_pages: wholeNumber(pages, 'Result pages'),
      limit: wholeNumber(limit, 'Images'),
    };
    stored.set(UPLOAD_SETTINGS, settings);
    const folder = upload.options.newGallery ? name.value.trim() : '';
    const headers = { 'X-Archive-Token': serverToken };
    let url;
    let init;
    if (link) {
      const body = { url: link, ...settings };
      if (folder) body.name = folder;
      url = `${upload.options.endpoint}/url`;
      init = { headers: { ...headers, 'Content-Type': 'application/json' }, body: JSON.stringify(body) };
    } else {
      const params = new URLSearchParams({ file_name: upload.file.name, ...settings });
      if (folder) params.set('name', folder);
      url = `${upload.options.endpoint}?${params}`;
      // Browsers leave the type empty for some files; the server checks the bytes.
      const type = upload.file.type || 'application/octet-stream';
      init = { headers: { ...headers, 'Content-Type': type }, body: upload.file };
    }
    submit.disabled = true;
    submit.textContent = link ? 'Downloading…' : 'Uploading…';
    const response = await fetch(url, { method: 'POST', cache: 'no-store', ...init });
    const result = await response.json().catch(() => ({}));
    if (!response.ok) throw new Error(result.error || `The server answered ${response.status}.`);
    dialog.close();
    await upload.options.onStarted(result);
  } catch (error) {
    showUploadError(error.message || String(error));
    submit.disabled = false;
    updateSubmit();
  }
}
