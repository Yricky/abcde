export function make(initial) {
  let state = initial;
  return {
    tag: "sample",
    get value() { return state; },
    set value(x) { state = x; },
    get name() { return this.tag; },
    set change(x) { this.tag = x; }
  };
}
