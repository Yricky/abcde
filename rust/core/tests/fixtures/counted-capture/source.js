export function indices(n) {
  const reads = [];
  for (let i = 0; i < n; ++i) {
    reads.push(() => i);
  }
  return reads;
}

export function values(items) {
  const reads = [];
  for (let i = 0; i < items.length; i++) {
    const value = items[i];
    reads.push(() => value);
  }
  return reads;
}

export function both(items, save) {
  for (let i = 0; i < items.length; ++i) {
    const value = items[i];
    save(() => [i, value], next => { i = next; });
  }
}

export function filter(items) {
  const reads = [];
  for (let i = 0; i < items.length; i++) {
    if (!items[i]) continue;
    const value = items[i];
    reads.push(() => value);
  }
  return reads;
}

export function until(n, stop) {
  for (let i = 0; i < n; i++) {
    const get = () => i;
    if (stop(get)) return get;
  }
  return null;
}
