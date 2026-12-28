export function choose(active, run, finish, after) {
    if (active) {
        try {
            run();
        } finally {
            finish();
        }
    } else {
        after();
    }
    return 42;
}

export function keep(run, recover, finish) {
    let result = 0;
    try {
        result = run();
    } catch (e) {
        result = recover(e);
    } finally {
        finish(result);
    }
    return result;
}

export function guarded(run, finish, report) {
    try {
        run();
    } finally {
        try {
            finish();
        } catch (e) {
            report(e);
        }
    }
}

export async function settle(job, finish) {
    let result = 0;
    try {
        result = await job();
    } finally {
        await finish(result);
    }
    return result;
}
