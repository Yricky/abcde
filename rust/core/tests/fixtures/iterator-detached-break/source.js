export function choose(items, test, map) {
    let result;
    for (const item of items) {
        if (test(item)) {
            result = map(item);
            break;
        }
        if (item.ok) {
            result = item.value;
            break;
        }
    }
    return result;
}
