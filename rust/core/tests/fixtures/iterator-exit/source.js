export function first(items, test) {
    for (const item of items) {
        if (test(item)) return item;
    }
    return null;
}
export function stop(items, test) {
    for (const item of items) {
        if (test(item)) return;
    }
}
export function mapped(items, test, map) {
    for (const item of items) {
        if (test(item)) return map(item);
    }
    return "end";
}
export function leave(items, test, finish) {
    for (const item of items) {
        if (test(item)) break;
    }
    return finish();
}
export function fail(items, test) {
    for (const item of items) {
        if (test(item)) throw item;
    }
}
