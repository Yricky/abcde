export function close(read, report, finish) {
    try {
        return read();
    } catch (err) {
        report(err);
    } finally {
        try { finish(); } catch {}
    }
    return 0;
}
export async function deferred(read, report, finish) {
    try {
        return await read();
    } catch (err) {
        await report(err);
    } finally {
        await finish();
    }
    return 0;
}
