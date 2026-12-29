export function consume(input) {
    let seen = 0;
    try {
        while (true) {
            if (input.next().ok) seen++;
        }
    } catch (error) {
        return [seen, error];
    }
}
export function select(input, stop, value) {
    try {
        let picked = value;
        while (input.more()) {
            const next = input.read();
            if (stop(next)) {
                picked = next;
                break;
            }
        }
        return [picked,value];
    } catch (error) { return error; }
}
