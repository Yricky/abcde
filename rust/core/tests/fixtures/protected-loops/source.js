export function inside(items, visit) {
    let i = 0;
    try {
        while (i < items.length) {
            if (!visit(items[i])) break;
            ++i;
        }
        return i;
    } catch (e) {
        return e;
    }
}
export function outside(items, visit, failed) {
    let i = 0;
    while (i < items.length) {
        try {
            visit(items[i]);
        } catch (e) {
            failed(e);
        }
        ++i;
    }
    return i;
}
export function nested(n, visit) {
    try {
        for (let i = 0; i < n; ++i) {
            for (let j = 0; j < n; ++j) {
                if (visit(i, j)) return j;
            }
        }
    } catch (e) {
        return e;
    }
    return -1;
}
