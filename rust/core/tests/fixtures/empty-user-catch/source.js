export function silent(read, after) {
    try { } catch (error) { read(error); }
    return after();
}
export function choose(enabled, failed, read, after) {
    if (enabled) {
        try { } catch (error) { failed(error); }
    } else {
        try { read(); } catch (error) { failed(error); }
    }
    return after();
}
