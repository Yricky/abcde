export function pair(xs) {
    const [key, value] = xs;
    return [key, value];
}
export function first(xs) {
    const [a] = xs;
    return a;
}
export function triple(xs) {
    const [a, b, c] = xs;
    return [a,b,c];
}
export function consume(rows, visit) {
    for (const [a, b] of rows) {
        visit(a, b);
    }
}
export function inside(xs) {
    try {
        const [a,b] = xs;
        return [a,b];
    } catch (e) {
        return e;
    }
}
export function discard(xs) {
    const [unused, result] = xs;
    return result;
}
