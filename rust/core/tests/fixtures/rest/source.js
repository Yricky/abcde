export function rest(...values) {
    return values;
}
export function partition(first, ...others) {
    return {first, others};
}
export function scoped(project) {
    return (first, ...xs) => project(first, xs);
}
export async function later(head, ...items) {
    await head();
    return items;
}
export function counted(a, b, ...values) {
    return [a, b, values, arguments.length];
}
export function defaults(a = 42, ...xs) {
    return [a, xs];
}
export class Values {
    constructor(...xs) {
        this.xs = xs;
    }
    pair(a, ...xs) {
        return [a, xs];
    }
}
export function saved(...xs) {
    return () => xs;
}
