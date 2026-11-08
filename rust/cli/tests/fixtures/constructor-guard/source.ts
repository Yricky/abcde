export class VerifyError extends Error {
    constructor(message) {
        super(message);
        this.name = "VerifyError";
    }
}
