export function choose(items, a, b) {
    for (const item of items) {
        if (a(item)) return item;
        if (b(item)) return false;
    }
    return null;
}
export function locate(items, test) {
    let n = 0;
    for (const item of items) {
        if (test(item)) return n;
        n++;
    }
    return -1;
}
export function decide(items, a, b) {
    for (const item of items) {
        if (a(item)) break;
        if (b(item)) return item;
    }
    return "end";
}
export function many(items, a, b, c) {
    for (const item of items) {
        if (a(item)) break;
        if (b(item)) break;
        c(item);
    }
    return "end";
}

export function later(items, test, value) {
    for (const item of items) {
        if (test(item)) return () => value;
    }
    return () => value;
}
