export class Forward extends ForwardBase {
    marker = 7;
}
export class Empty extends ForwardBase {}
export class FieldFailure extends ForwardBase {
    marker = forwardField();
}
// A readable export must not capture the emitter's intrinsic Symbol reference.
export const Symbol = 17;
