export function nested(rows, skip, use) {
    const values = [];
    for (let i = 0; i < rows.length; i++) {
        if (skip(i)) {
            use(i, undefined);
            continue;
        }
        let current;
        try { current = rows[i](); }
        catch (err) { current = [err]; }
        for (let j = 0; j < current.length; j++) {
            values.push(use(i, current[j]));
        }
    }
    return values;
}

export function until(more, read, finish) {
    while (more()) {
        if (read()) return;
    }
    try { return finish(); } catch (err) { return err; }
}

export function carry(more, choose, use) {
    let previous = 0;
    try {
        while (more()) {
            if (choose(previous)) {
                previous = use(previous);
                continue;
            }
            use(0);
            previous = 0;
        }
    } catch (err) { return [previous, err]; }
    return previous;
}
