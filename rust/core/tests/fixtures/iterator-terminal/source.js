export function first(items) {
    for (const item of items) return item;
}
export function required(items, fail) {
    for (const item of items) throw fail(item);
}
export function find(items, test) {
    for (const item of items) {
        for (let i = 0; i < item.length; i++) {
            if (test(item[i])) return item;
        }
    }
}
export function visit(groups, use) {
    try {
        for (const group of groups) {
            for (const item of group.items) {
                if (item) use(item);
            }
        }
    } catch (error) { return error; }
}
