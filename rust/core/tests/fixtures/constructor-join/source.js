export class Choose extends Parent {
    constructor(value, log) {
        if (value > 0) super(value);
        else if (value < 0) super(-value);
        else log(value);
    }
}
export class Either extends Parent {
    constructor(flag) {
        if (flag) super('a');
        else super('b');
    }
}
