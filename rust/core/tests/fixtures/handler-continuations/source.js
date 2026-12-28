export function fallback(enabled, run, report, after) {
    if (enabled) {
        try {
            return run();
        } catch (e) {
            report(e);
        }
    }
    return after();
}

export function silent(enabled, run, after) {
    if (enabled) {
        try {
            return run();
        } catch {}
    }
    return after();
}

export async function retry(run, report) {
    for (let i = 0; i < 3; ++i) {
        try {
            return await run(i);
        } catch (e) {
            report(e, i);
        }
    }
    return -1;
}

export function nested(run, report, notify, after) {
    try {
        run();
    } catch (e) {
        try {
            report(e);
            notify('ok');
        } catch (failure) {
            notify(failure);
        }
    }
    return after();
}
