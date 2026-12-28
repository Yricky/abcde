export function compose(owner, next, values) {
    return owner.call(owner.head, next(), ...values);
}
export function prefixed(head, values) {
    return ['tag', head, ...values];
}
export function maybe(head, values) {
    return [head, ...(values ?? [])];
}
export function forward(owner, ...values) {
    return owner.call(42, ...values);
}
export function valuesOrFail(head, values, failed) {
    try {
        return [head(), ...values];
    } catch (e) {
        return failed(e);
    }
}
export function forwardOrEmpty(owner, values) {
    return owner.call(...(values ?? []));
}
