export class Register extends Parent {
    constructor(value) {
        super(() => this.value, value);
        this.value = value;
    }
}
export class Both extends Parent {
    constructor(value) {
        super(check => check ? this.read() : value);
        this.read = () => value;
    }
}
export class Defer extends Parent {
    constructor(value) {
        super(() => () => this.value);
        this.value = value;
    }
}
export class Ordinary extends Parent {
    constructor(value) {
        super(() => value);
        this.later = () => this.value;
        this.value = value;
    }
}
