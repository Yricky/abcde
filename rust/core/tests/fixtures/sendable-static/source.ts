export let M = class SharedValues {
    static first: number = -12;
    static pi: number = 3.125;
    static alive: boolean = true;
    static info: string | undefined;
    static end: null = null;
    static text: string = "okay";
    count: number;
    constructor() { "use sendable"; this.count = 1; }
    static read() { return SharedValues.first; }
    static list() { return [new SharedValues()]; }
};
export let Flags = class Options {
    static done: boolean = false;
    constructor() { "use sendable"; }
};
