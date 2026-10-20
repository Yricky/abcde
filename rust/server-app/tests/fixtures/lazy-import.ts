import lazy { value, update } from './dep';
import { marker } from './eager';
export function read() { return value; }
export function change() { update(); return value; }
export const eagerValue = marker;
export function discard() { value; return 0; }
