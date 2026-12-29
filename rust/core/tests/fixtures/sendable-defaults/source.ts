export let M = class Envelope {
    count: number;
    constructor(count: number = 1) {
        "use sendable";
        this.count = count;
    }
    add(x: number, y: number = x + 2) { return this.count + x + y; }
    static first(x: number = 10, y: number = x) { return y; }
    static async total(x: number = 1, ...values: number[]) { return (await x) + values.length; }
    size(x: number, ...rest: number[]) { return x + rest.length; }
};
