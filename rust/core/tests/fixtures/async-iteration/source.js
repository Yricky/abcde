export async function consume(items, write) {
    for (const item of items) {
        write(item);
    }
    return 1;
}
export async function collect(items, read) {
    const out = [];
    for (const item of items) {
        out.push(await read(item));
    }
    return out;
}
export async function catchOne(job, onError) {
    try {
        return await job();
    } catch (err) {
        return onError(err);
    }
}
