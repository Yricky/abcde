export function pair(a, b) {
    return [...a, ...b];
}
export function triple(prefix, a, b, c) {
    return [prefix, ...a, ...b, ...c];
}
export function merge(a, b, object) {
    return object.call(...a, ...b);
}
export function fetched(first, second) {
    return [...first.items, ...second.items];
}
export function evaluate(a, getNext) {
    return [...a, ...getNext()];
}
export function caught(a, b, fail) {
    try {
        return [...a, ...b];
    } catch (e) {
        return fail(e);
    }
}
