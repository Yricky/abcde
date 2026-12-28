export function cleanup(run, finish) {
    try {
        run();
    } finally {
        finish();
    }
    return 42;
}
export function handled(run, recover, finish) {
    try {
        run();
    } catch (e) {
        recover(e);
    } finally {
        finish();
    }
}
export function returned(run, finish) {
    try {
        return run();
    } finally {
        finish();
    }
}
export async function settled(job, recover, finish) {
    try {
        await job();
    } catch (e) {
        recover(e);
    } finally {
        finish();
    }
}
