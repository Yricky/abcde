export function choose(items, check) {
    try {
        for (const item of items) {
            if (check(item)) return item;
        }
    } catch (err) { return this.report(err); }
    return this.none();
}
export async function check(items, test) {
    for (const item of items) {
        if (await test(item)) return item;
    }
    return null;
}
export function find(items, test) {
    try {
        for (const item of items) {
            if (test(item)) break;
        }
    } catch (err) {return err;}
    return 42;
}
