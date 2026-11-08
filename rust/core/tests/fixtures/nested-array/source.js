export function nested(input) {
    return [{routeName: input.name, builder: () => 42}];
}
export function caught(input) {
    try { return [{routeName: input.name, builder: () => 42}]; }
    catch (error) { return error; }
}
export function functions() { return [() => 42]; }
