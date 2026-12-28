export function sum(items) {
    let total = 0;
    for (const item of items) {
        total += item.weight + 0;
    }
    return total;
}
export function best(items) {
    let selected;
    for (const item of items) {
        if (!selected || item.weight > selected.weight) {
            selected = item;
        }
    }
    return selected;
}
