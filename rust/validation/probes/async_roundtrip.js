// Source for no-await async compiler round-trip validation (not an ABC fixture).
export class C {
  async value(x) { return x; }
  static async fail(x) { throw x; }
  async empty() {}
  async read() { return this.valueField; }
}
export async function echo(x) { return x; }
