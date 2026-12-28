export function via(x) {
    return sibling(x);
}
function sibling(x) {
    return x + 1;
}

export function parity() {
    function even(n) { return n === 0 || odd(n - 1); }
    function odd(n) { return n !== 0 && even(n - 1); }
    return even;
}

export function factory() {
    function read() { return counter++; }
    var counter = 0;
    return () => read();
}

export function count(n) {
    return n ? 1 + count(n - 1) : 0;
}

export function indirect() {
    return () => indirect;
}

export function right(n) {
    return n ? left(n - 1) : "right";
}
export function left(n) {
    return n ? right(n - 1) : "left";
}
