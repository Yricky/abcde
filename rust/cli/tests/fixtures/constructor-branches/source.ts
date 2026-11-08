export class BranchCaptured extends BranchBase {
    constructor(value = -1, callback = undefined) {
        super(value);
        if (typeof callback === "function") this.callback = callback;
        this.read = () => this.value;
        this.marker = 7;
    }
}
export class BranchPlain extends BranchBase {
    constructor(value = -1, enabled = false) {
        super(value);
        if (enabled) this.marker = 11;
    }
}
export function ordinaryCapture(value) { return () => value; }
