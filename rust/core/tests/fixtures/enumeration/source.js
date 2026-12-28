export function keys(object, visit) {
  for (const key in object) {
    visit(key);
  }
}

export function contains(object, wanted) {
  for (const key in object) {
    if (wanted === key) return true;
  }
  return false;
}

export function own(object, output) {
  for (const key in object) {
    if (!Object.prototype.hasOwnProperty.call(object, key)) continue;
    output[key] = object[key];
  }
  return output;
}

export function repeat(object, visit) {
  for (const key in object) {
    for (let i = 0; i < 2; ++i) visit(key, i);
  }
}
