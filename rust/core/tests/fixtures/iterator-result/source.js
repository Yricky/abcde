export function find(items, test) {
    let found;
    for (const item of items) {
        if (test(item)) {
            found = item;
            break;
        }
    }
    return found;
}
export function pick(items, test, fallback) {
    let value = fallback;
    for (const item of items) {
        if (test(item)) {
            value = item;
            break;
        }
    }
    return value;
}
export function collect(items, limit) {
    let text = "";
    let cursor = 0;
    for (const item of items) {
        if (item >= limit) break;
        text = text + item;
        cursor = item;
    }
    return [limit, cursor, text];
}
export function two(items, test) {
    let first;
    let second;
    for (const item of items) {
        if (test(item)) {
            first = item;
            second = item.value;
            break;
        }
    }
    return [first, second];
}
