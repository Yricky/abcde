export function select(replace) {
    const current = replace(this);
    return current || this;
}
export function assign(replace, value) {
    const out = replace(this) || this;
    out.value = value;
    return out;
}
export function keep(replace, fallback) {
    const earlier = this;
    const receiver = replace(earlier) || earlier;
    return [receiver, function() { return this; }, fallback];
}
export function invoke(other = this) {
    return other.run();
}
