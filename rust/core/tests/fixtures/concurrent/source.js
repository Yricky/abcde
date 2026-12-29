import { map } from "tools";
import { check } from "gates";

export function run(x) {
    "use concurrent";
    if (!check(x)) return x;
    return map(check(x));
}

export function ignore(action) {
    "use concurrent";
    action();
}

export async function task(x) {
    "use concurrent";
    try { return map(await check(x)); }
    catch (error) { return map(error); }
}

export function nested(x) {
    "use concurrent";
    return x(() => map(1));
}
