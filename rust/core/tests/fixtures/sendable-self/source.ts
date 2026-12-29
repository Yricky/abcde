export let Memo = class Holder {
    count: number;
    constructor() { "use sendable"; this.count = 1; }
    same(value: any) { return value === Holder; }
    static instance() { return new Holder(); }
};
export let Other = class Separate {
    constructor() { "use sendable"; }
    static async self() { return Separate; }
};
