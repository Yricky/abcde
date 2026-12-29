export function count(items) {
    let total = 0;
    for (const ignored of items) { total++; }
    return total;
}
export function visit(items, notify) {
    for (const ignored of items) { notify(); }
}
