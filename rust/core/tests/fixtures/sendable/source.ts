export class Message {
  value: number = 1;
  constructor() { "use sendable"; }
  read(): number { return this.value; }
}
