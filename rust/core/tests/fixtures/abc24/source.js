import { seed } from './dep.js';
export function imported(value) { return seed + value; }
export function plus(a, b) { return a + b; }
export function invoke(receiver, value) { return receiver.method(value); }
export function factory(value) { return () => value; }
export class Box {
  constructor(value) { this.value = value; }
  read() { return this.value; }
}
