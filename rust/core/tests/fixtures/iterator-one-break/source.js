export function takeOne(items, visit) {
    for (const item of items) {
        visit(item);
        break;
    }
}
export function takeGuarded(items, visit) {
    try {
        for (const item of items) {
            visit(item);
            break;
        }
    } catch (e) {
        return e;
    }
    return true;
}
