export function scan(xs, visit) {
    try {
        for (const x of xs) {
            if (visit(x)) return true;
        }
    } catch (e) { return e; }
    return false;
}

export function run(xs, test) {
    let hit = false;
    for (const x of xs) {
        hit = test(x);
        if (hit) break;
    }
    return hit;
}
