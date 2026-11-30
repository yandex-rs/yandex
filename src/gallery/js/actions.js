// Move an image between Kept and Review, or delete it (needs `yandex --serve`).
let busy = false;

async function manageCurrent(action) {
  if (manageGroup.hidden || busy || !levels.length) return;
  const item = current();
  if (action === 'move') action = item.status === 'review' ? 'keep' : 'review';
  if (action === 'delete' && !confirm(
    `Delete image ${item.order + 1}?\n\nThe file is removed from disk. The index keeps its URL, so later runs will not download it again.`,
  )) return;
  const { items: entries, index } = level();
  const chain = via();
  busy = true;
  manageGroup.setAttribute('aria-busy', 'true');
  try {
    const state = await api('api/manage', { id: item.id, action });
    item.status = state.status;
    item.path = state.path;
    if (!item.path) {
      byId.delete(item.id);
      similar.delete(item.id);
      for (const [seed, related] of similar) {
        const rest = related.filter(entry => entry !== item);
        if (rest.length) similar.set(seed, rest);
        else similar.delete(seed);
      }
    }
    refreshHeader();
    refreshGrid(shown);
    showToast(element('span', {
      textContent: action === 'delete' ? `Deleted image ${item.order + 1}.` : `Moved image ${item.order + 1} to ${STATUS_LABELS[item.status]}.`,
    }));
    toastTimer = setTimeout(hideToast, 3000);
    // Stay on the image if it still belongs here; otherwise show its neighbor.
    if (buildLevels(list, item.id, chain)) {
      navigate({ image: item.id, via: chain });
    } else {
      const neighbor = [...entries.slice(index + 1), ...entries.slice(0, index).reverse()]
        .find(entry => entry.path && buildLevels(list, entry.id, chain));
      if (neighbor) navigate({ image: neighbor.id, via: chain });
      else if (chain.length) navigate({ image: chain[chain.length - 1], via: chain.slice(0, -1) });
      else closeViewer();
    }
  } catch (error) {
    showToast(element('span', {
      textContent: `${error.message || error} Is yandex --serve still running?`,
    }));
  } finally {
    busy = false;
    manageGroup.removeAttribute('aria-busy');
  }
}

moveButton.addEventListener('click', () => manageCurrent('move'));
deleteButton.addEventListener('click', () => manageCurrent('delete'));
