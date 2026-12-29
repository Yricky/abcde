export const max = 0xffffffffffffffffn;
export const huge = 12345678901234567890123456789012345678901234567890n;
export function literals() {
    return [0n, 0b101001n, 0o755n, 0X10000000000000001n, -12345678901234567890n];
}
export function compute(value) {
    try {
        return (value + 9007199254740993n) * 3n;
    } catch (error) {
        return error;
    }
}
