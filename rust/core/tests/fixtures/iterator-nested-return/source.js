export function search(groups, key) {
    for (const group of groups) {
        for (const item of group.items) {
            if (item.id === key) return item;
        }
    }
}
export function deep(groups, key) {
    for (const group of groups) {
        for (const row of group.rows) {
            for (const item of row.items) {
                if (item.id === key) return item;
            }
        }
    }
}
