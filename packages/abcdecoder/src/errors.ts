/** Structured error shared by every Abcdecoder provider and transport. */
export class AbcdecoderError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = "AbcdecoderError";
    this.code = code;
  }
}
