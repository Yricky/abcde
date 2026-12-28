export class Generated extends ReceiverBase {
    read = () => this.value;
}
export class Nested extends ReceiverBase {
    constructor(value) {
        super(value);
        this.make = x => () => this.value + x;
    }
}
export class Chained extends ReceiverBase {
    constructor(value) {
        super(value);
        this.make = x => {
            const f = () => x;
            return this.combine(f);
        };
    }
}
