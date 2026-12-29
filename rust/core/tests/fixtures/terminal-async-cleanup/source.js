export async function closeAfter(read, file) {
    try {
        const value = await read();
        return value;
    } catch (error) { return undefined; }
    finally {
        try { await file.close(); } catch {}
    }
}
