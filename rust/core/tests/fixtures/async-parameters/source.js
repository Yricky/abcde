export async function replace(task, value) { value = await task(value); return value.id; }
export async function choose(task, a, b, c, d) {
    if (d) d = await task(a, b);
    if (a) a = await task(d, c);
    return [a,b,c,d];
}
export async function capture(task) {
    let x;
    const read = () => x;
    x = await task(read);
    return read;
}
