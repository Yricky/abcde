export const captured = () => this;
export function dynamic() { return this; }
export const same = () => captured() === this;
