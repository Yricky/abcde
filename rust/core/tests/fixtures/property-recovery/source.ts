// Compiled with the DevEco es2abc compiler at optimization levels 0 and 2.
export function fresh(input) { return [input.value]; }
export function protectedFresh(input) { try { return [input.value]; } catch (error) { return error; } }
export function accessors(key) {
  try {
    return { get [key]() { return this.value; }, set [key](value) { this.value = value; } };
  } catch (error) { return error; }
}
export function named() {
  return class Example {
    get field() { return this.value; }
    set field(value) { this.value = value; }
    static get field() { return this.value; }
    static set field(value) { this.value = value; }
  };
}
