export function remove(object, key) {
    return delete object[key];
}
export function removeName(object) {
    return delete object.name;
}
export function guarded(object, key) {
    try { return delete object[key]; }
    catch (error) { return error; }
}
export function cast(value) {
    return +value;
}
export function castGuarded(value) {
    try { return +value; }
    catch (error) { return error; }
}
export function sideEffects(object, key, value) {
    delete object[key];
    +value;
}
