export const twice = async (value) => (await value) * 2;
export const empty = async value => value;
export function adder(v) {
  return async (a, b) => v + await a + b;
}
export function capture() {
  return async (a) => this.f(await a);
}
