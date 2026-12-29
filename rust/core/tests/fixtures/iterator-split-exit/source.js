export function choose(items, test, fallback, enabled) {
    let result = fallback;
    if (enabled) {
        for (const item of items) {
            if (test(item)) {
                result = item;
                break;
            }
        }
    }
    return [result, fallback];
}
