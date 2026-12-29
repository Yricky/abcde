import type { Abcdecoder } from "./backend";
import { AbcdecoderError } from "./errors";
import type { WorkerIncoming } from "./protocol";
import {
  AbcdecoderImpl,
  SessionRuntime,
  type RuntimeEnvironment,
  type WorkerPort,
} from "./runtime";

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

export interface CreateAbcdecoderOptions {
  /** Override URL for fetching abcdecoder.wasm; defaults to the asset shipped next to browser.js. */
  wasmUrl?: string | URL;
}

/**
 * Browser factory: runs WASM inside a dedicated Web Worker and returns the
 * pure core Abcdecoder interface. Page open-file UI belongs to the host page.
 */
export async function createAbcdecoder(
  options?: CreateAbcdecoderOptions,
): Promise<Abcdecoder> {
  const overrideUrl = options?.wasmUrl;
  const env: RuntimeEnvironment = {
    createPort(): WorkerPort {
      const worker = new Worker(
        new URL("./browser-worker.js", import.meta.url),
        { type: "module" },
      );
      return {
        post(message: WorkerIncoming, transfer?: unknown[]) {
          if (transfer && transfer.length > 0) {
            worker.postMessage(message, transfer as Transferable[]);
          } else {
            worker.postMessage(message);
          }
        },
        terminate() {
          worker.terminate();
        },
        setMessageHandler(handler) {
          worker.onmessage = (event: MessageEvent) => handler(event.data);
        },
        setErrorHandler(handler) {
          worker.onerror = (event: ErrorEvent) => {
            event.preventDefault?.();
            handler(new Error(event.message || "WASM worker error"));
          };
          worker.onmessageerror = () => {
            handler(new Error("WASM worker message deserialization error"));
          };
        },
      };
    },
    async loadWasmBytes(): Promise<Uint8Array> {
      const url = overrideUrl ?? new URL("./abcdecoder.wasm", import.meta.url);
      let response: Response;
      try {
        response = await fetch(url);
      } catch (error) {
        throw new AbcdecoderError(
          "wasm_load_failed",
          error instanceof Error ? error.message : String(error),
        );
      }
      if (!response.ok) {
        throw new AbcdecoderError(
          "wasm_load_failed",
          `Failed to fetch WASM (${response.status})`,
        );
      }
      return new Uint8Array(await response.arrayBuffer());
    },
  };
  const runtime = new SessionRuntime(env);
  await runtime.init();
  return new AbcdecoderImpl(runtime);
}
