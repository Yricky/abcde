export function Factory(value) {
    this.value = value;
    return () => [new.target, this, value];
}
export async function delayed(value) {
    const read = () => [new.target, this, value];
    await value;
    return read;
}
