export function around(items, visit, failed) {
    try {
        for (const item of items) {
            visit(item);
        }
    } catch (e) {
        return failed(e);
    }
    return 1;
}
export function within(items, visit, failed) {
    for (const item of items) {
        try {
            visit(item);
        } catch (e) {
            failed(e);
        }
    }
    return 2;
}
export function nested(items, visit) {
    for (const group of items) {
        for (const item of group) {
            visit(group, item);
        }
    }
}
