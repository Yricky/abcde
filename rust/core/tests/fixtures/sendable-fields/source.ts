export class Packet<T> {
    count: number = 4;
    text: string | undefined;
    flag: boolean | null;
    stamp: bigint;
    mixed: string | number;
    payload: T;
    other: T | undefined;
    constructor(value: T) {
        "use sendable";
        this.payload = value;
    }
    get() { return this.payload; }
}
