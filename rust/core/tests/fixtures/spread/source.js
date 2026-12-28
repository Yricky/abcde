export function invoke(fn, values) { return fn(...values); }
export function construct(Fn, values) { return new Fn(...values); }
export function method(o, values) { return o.fn(...values); }
export function copy(o) { return [...o.items]; }
export function copyResult(o) { return [...o.items()]; }
export function assign(o, values) { o.values = [...values]; }
