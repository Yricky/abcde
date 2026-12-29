export class Spread extends Parent {
    constructor(...args) { super(...args); }
}
export class Args extends Parent {
    constructor() { super(...arguments); this.count = arguments.length; }
}
export class Select extends Parent {
    constructor(value) {
        if (value instanceof Array) super(...value);
        else super(value);
    }
}
