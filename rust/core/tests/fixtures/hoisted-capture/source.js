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
