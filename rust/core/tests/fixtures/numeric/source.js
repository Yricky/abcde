export function postfix(value) { return value++; }
export function caught(value) {
  try { return value++; } catch (error) { return error; }
}
export function update(input) { return input.value++; }
