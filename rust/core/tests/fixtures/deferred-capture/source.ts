export function deferred(early, initial) {
    const read = () => value;
    let before;
    if (early) {
        try { read(); } catch (error) { before = error.name; }
    }
    let value = initial;
    const write = next => { value = next; };
    return {read, write, before};
}
export function escaped(publish, initialize) {
    const read = () => value;
    publish(read);
    let value = initialize();
    return read;
}
export function guarded(publish, initial) {
    const read = () => {
        try { return value; } catch (error) { return error.name; }
    };
    publish(read);
    let value = initial;
    return read;
}
export function earlyWrite(publish, initial) {
    const write = next => { value = next; };
    publish(write);
    let value = initial;
    return {read: () => value, write};
}
export function asyncFactory(value) {
    let saved = value;
    return async function read() { await value; return saved; };
}
