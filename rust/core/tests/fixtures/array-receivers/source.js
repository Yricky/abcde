export class Collector extends ArrayBase {
  constructor(value) {
    super(value);
    this.items = [this.value, this.read()];
  }
}
export function suffix(values, next) {
  return [...values, next(), 42];
}
export function prefixed(first, values, last) {
  return [first, ...values, last];
}
