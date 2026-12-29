export async function query(open, report) {
    let file;
    try {
        file = open.open(report);
        const result = await file.read();
        return this.convert(result.value) ?? {ok:true};
    } catch (err) {
        report(err);
        return {ok:true};
    } finally {
        if (file) await file.close();
    }
}
