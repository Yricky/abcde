export function groups(items, keys, visit) {
    for (const group of items) {
        for (const key of keys(group)) {
            visit(group, key);
        }
    }
}

export function optional(use, items, visit, otherwise, after) {
    if (use) {
        for (const item of items) {
            visit(item);
        }
    } else {
        otherwise();
    }
    return after();
}

export function repeat(groups, visit) {
    for (const group of groups) {
        let i = group.count;
        while (i > 0) {
            visit(group, i);
            --i;
        }
    }
}

export function ignore(items, visit) {
    try {
        for (const item of items) {
            try {
                visit(item);
            } catch {}
        }
    } catch {}
}
