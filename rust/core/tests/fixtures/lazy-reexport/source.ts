import lazy { value as alias, update } from "./dep";
import { sync } from "./dep";
export { alias as value, alias as current, update as change, sync as eager };
export function read() { return alias; }
