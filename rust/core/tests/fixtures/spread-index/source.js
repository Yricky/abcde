export function when(flag, values) {
    if (flag) return [...values];
    return null;
}
export function collect(items, consume) {
    for (let i = 0; i < items.length; ++i) {
        consume(...items[i]);
    }
}
export function twice(first, second, receiver) {
    if (first.length > 0) receiver.add(...first);
    if (second.length > 0) receiver.add(...second);
}
