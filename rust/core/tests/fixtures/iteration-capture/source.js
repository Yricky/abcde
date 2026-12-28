export function snapshot(items) {
  const callbacks = [];
  for (const item of items) {
    callbacks.push(() => item);
  }
  return callbacks.map(read => read());
}

export function counter(items) {
  const callbacks = [];
  for (let item of items) {
    callbacks.push([() => ++item, () => item]);
  }
  return callbacks;
}

export function nested(rows) {
  const callbacks = [];
  for (const row of rows) {
    for (const item of row) {
      callbacks.push(() => [row[0], item]);
    }
  }
  return callbacks;
}

export function deferred(items, save) {
  for (const item of items) {
    const read = () => value;
    save(read);
    const value = item;
  }
}
