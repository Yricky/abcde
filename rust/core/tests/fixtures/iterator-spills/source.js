export async function visit(items) {
    for (const item of items) {
        try {
            await this.visit(item);
        } catch (error) {
            this.failed(error, item, item.id + " failed", item.kind);
        }
    }
}
export async function retain(items, after) {
    for (const item of items) {
        try {
            await this.visit(item);
        } catch (error) {
            this.failed(error, item, item.id + " failed", item.kind);
        }
        after(item);
    }
}
