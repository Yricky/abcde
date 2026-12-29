export class Guarded extends Parent {
    constructor(value, read) {
        super(value);
        try { this.value = read(value); }
        catch (error) { this.error = error; }
    }
}
export class Collect extends Parent {
    constructor(input) {
        super();
        for (const item of input) super.add(item);
    }
}
export class Deferred extends Parent {
    constructor(read) {
        super();
        try { this.take = read(() => this); }
        catch (error) { this.take = () => error; }
    }
}
