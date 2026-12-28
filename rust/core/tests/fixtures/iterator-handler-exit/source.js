export function fail(items, visit, report) {
    for (const item of items) {
        try {
            visit(item);
        } catch (error) {
            report(error);
            throw error;
        }
    }
    return 1;
}
export async function reject(items, visit, report) {
    for (const item of items) {
        try {
            await visit(item);
        } catch (error) {
            report(error);
            throw error;
        }
    }
    return 2;
}
export function after(items, visit, report, test) {
    for (const item of items) {
        try {
            visit(item);
        } catch (error) {
            report(error);
        }
        if (test(item)) return item;
    }
}
export function before(items, visit, report, test) {
    for (const item of items) {
        if (test(item)) break;
        try {
            visit(item);
        } catch (error) {
            report(error);
        }
    }
}
