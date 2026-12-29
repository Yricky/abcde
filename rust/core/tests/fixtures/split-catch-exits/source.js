export function filter(groups, read, failure, write) {
    for (let i = 0; i < groups.length; ++i) {
        let value;
        try { value = read(groups[i]); }
        catch (err) { failure(err); continue; }
        write(value);
    }
}
export async function each(items, read, report, use) {
    for (const item of items) {
        let value;
        try { value = await read(item); }
        catch (err) { report(err); continue; }
        use(value);
    }
}
export async function retry(step, fail, done) {
    for (let i = 0; i < 3; i++) {
        try { return await step(i); }
        catch (err) {
            if (fail(err)) break;
        }
    }
    return done();
}

export async function ordered(input, step, next, fail, done) {
    for (let i=0; i<6; ++i) {
        let current;
        try {
            current = await step(input);
            if (current.skip) continue;
            current = current.value;
        } catch (e) { fail(e); continue; }
        try { current = await next(current); }
        catch (e) { fail(e); continue; }
        return done(current);
    }
    return done();
}
