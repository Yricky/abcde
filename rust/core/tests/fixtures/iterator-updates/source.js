export function latest(items, convert) {
    let value;
    for (const item of items) {
        try {
            if (item.ok) value = convert(item);
        } catch {}
    }
    return value;
}
export function both(items) {
    let x, y;
    for (const item of items) {
        if (item.first) {
            try { x = item.read(); } catch {}
        } else {
            try { y = item.read(); } catch {}
        }
    }
    return [x,y];
}
