export async function read(service, finish) {
    let value;
    try {
        value = await service.read();
    } finally {
        await finish();
    }
    return service.done(value);
}
export function collect(input, read, apply) {
    const out = [];
    for (let i=0; i<input.length; ++i) {
        const item = input[i];
        if (item.active) {
            try { read(item); }
            catch {}
            finally { out.push(apply(item)); continue; }
        }
        out.push(apply(item));
    }
    return out;
}
export function nested(service, finish, failure) {
    let current = null;
    try {
        try { current = service.read(); }
        finally { finish(); }
        return service.done(current);
    } catch (error) {
        return failure(error, current);
    }
}
