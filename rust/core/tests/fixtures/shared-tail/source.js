export function guarded(s) {
    try {
        if (s.a || s.b || s.c) {
            if (s.accept()) return s.run();
            s.skip();
        }
    } catch (e) {
        return s.recover(e);
    }
    return s.finish();
}

export function each(list, s) {
    for (const item of list) {
        if (item.a || item.b || item.c) {
            if (s.accept()) s.run();
            else s.skip();
        }
    }
    return s.finish();
}
