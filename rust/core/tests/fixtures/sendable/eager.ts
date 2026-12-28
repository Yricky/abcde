export class Codec {
  constructor() { "use sendable"; }
  static encode(value: string): string { return value + "abc"; }
}
