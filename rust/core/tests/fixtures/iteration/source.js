export function run(s, values) {
  for (const v of values) { s.consume(v); }
  return s.done();
}

export function loop(values) {
  const list = [];
  for (const v of values) { list.push(v); }
  return list;
}

export function sequential(values, rest) {
  const list = [];
  for (const v of values) { list.push(v); }
  for (const v of rest) { list.push(v); }
  return list;
}

export function encode(s, o) {
  for (const v of o.items) { s.consume(v); }
  return s.done();
}

export function branch(s, values) {
  for (const v of values) {
    if (v) s.a(v);
    else s.b(v);
  }
}

export function skip(s, values) {
  for (const v of values) {
    if (v == null) continue;
    s.a(v);
  }
}

export function inner(values, s) {
  for (const item of values) {
    s.write(item.foo ? item.x : item.y);
  }
}
