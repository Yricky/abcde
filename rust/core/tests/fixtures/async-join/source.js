export async function choose(flag, read, log) {
    if (flag) {
        await read(1);
    } else {
        log(2);
    }
    return log(3);
}
export async function after(flag, read, log) {
    try {
        if (flag) await read(1);
        else await read(2);
        return log(3);
    } catch (e) {
        return log(e);
    }
}
export async function repeat(n, read) {
    while (n > 0) {
        --n;
        if (n % 2) await read(n);
        else await read(-n);
    }
    return n;
}
