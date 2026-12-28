export async function early(service, input, onError) {
    try {
        const value = await service.read(input);
        if (value) return value;
        return service.other(input);
    } catch (e) {
        return onError(e, input);
    }
}
export async function receiver(input) {
    try {
        const value = await this.read(input);
        if (value) return value;
        return this.other(input);
    } catch (e) {
        return this.failed(e);
    }
}
export async function first(items, test) {
    for (const item of items) {
        if (await test(item)) return item;
    }
}
