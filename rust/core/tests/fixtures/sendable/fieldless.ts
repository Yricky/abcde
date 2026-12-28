import lazy { Test } from "./dep";
import { Other } from "./extra";

export class MsgCodec {
  constructor() { "use sendable"; }
  encode(x, y) {
    if (x == null) return Test.no();
    return Other.value(x, y);
  }
  static tag(value) { return value.tag; }
}
