// Archive data embedded by the Rust renderer, and small DOM helpers.
const $ = id => document.getElementById(id);
const data = JSON.parse($('archive-data').textContent);
const ID = /^[0-9a-f]{64}$/;
const PAGE = 200;
const STRIP_WINDOW = 160;
const STATUS_LABELS = { all: 'All', keep: 'Kept', review: 'In review', discard: 'Discarded' };

const prepare = (item, order) => ({
  ...item,
  order,
  ratio: Math.max(0.35, Math.min(3.5, item.width / Math.max(1, item.height) || 1)),
});
const items = data.items.map(prepare);
const byId = new Map();
const similar = new Map();

function reindex(links) {
  byId.clear();
  for (const item of items) if (item.path) byId.set(item.id, item);
  similar.clear();
  for (const [seed, ids] of Object.entries(links || {})) {
    const related = ids.map(id => byId.get(id)).filter(Boolean);
    if (byId.has(seed) && related.length) similar.set(seed, related);
  }
}
reindex(data.similar);

// Fold fresher data from `yandex --serve` into the page. Entries are only
// appended to the index, so existing items keep their identity and order.
function mergeData(fresh) {
  const known = new Map(items.map(item => [item.id, item]));
  fresh.items.forEach((raw, order) => {
    const existing = known.get(raw.id);
    if (existing) Object.assign(existing, raw);
    else items.push(prepare(raw, order));
  });
  reindex(fresh.similar);
}
const children = item => similar.get(item.id) || [];
// Images whose similar results include this one.
const seedsOf = item => [...similar]
  .filter(([, related]) => related.includes(item))
  .map(([seed]) => byId.get(seed))
  .filter(Boolean);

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
const STACK = '<rect x="4" y="8" width="12" height="12" rx="2"/><path d="M8 4h10a2 2 0 0 1 2 2v10"/>';
