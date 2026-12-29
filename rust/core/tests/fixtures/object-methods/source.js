import { observe } from "dependency";

export function make(start) {
  let count = start;
  return {
    tag: "test",
    read() { return this.tag; },
    add(n) { count += n; return observe(count); },
    async next(n) { return await observe(count + n); },
    parent() { return super.read(); }
  };
}

export function pair() {
  return {
    format(a, b = 3) { return a + b; },
    "two words"(...args) { return args; }
  };
}
