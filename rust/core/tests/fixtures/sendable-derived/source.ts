import { Base } from "./base";
import lazy { Another } from "./lazy";
export class Child extends Base {
    count: number;
    constructor(value: number) { "use sendable"; super(value); this.count = 2; }
    read() { return this.count; }
}
export class Forward extends Another {
    constructor(...values: number[]) { "use sendable"; super(...values); }
}
