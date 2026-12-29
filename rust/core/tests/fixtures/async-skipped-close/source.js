export async function each(items, read) {
    for (const item of items) {
        try {
            await read(item);
        } catch {}
    }
    return 1;
}
