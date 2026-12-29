import { fileURLToPath } from "node:url";
import type { Abcdecoder } from "./backend";
import { createNodeAbcdecoder, type CreateAbcdecoderOptions } from "./node-common";

export type * from "./types";
export type {
  Abcdecoder,
  CallOptions,
  MediaResult,
  OpenSessionOptions,
  Progress,
  TaskState,
} from "./backend";
export { AbcdecoderError } from "./errors";
export { revokeMediaUrl } from "./media";
export type { CreateAbcdecoderOptions } from "./node-common";

/** Node ESM factory: runs WASM inside a worker_threads Worker. */
export function createAbcdecoder(
  options?: CreateAbcdecoderOptions,
): Promise<Abcdecoder> {
  const distDir = fileURLToPath(new URL(".", import.meta.url));
  return createNodeAbcdecoder(distDir, options);
}
