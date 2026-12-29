import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Worker as NodeWorker } from "node:worker_threads";
import type { Abcdecoder } from "./backend";
import { AbcdecoderError } from "./errors";
import type { WorkerIncoming } from "./protocol";
import {
  AbcdecoderImpl,
  SessionRuntime,
  type RuntimeEnvironment,
  type WorkerPort,
} from "./runtime";

export interface CreateAbcdecoderOptions {
  /** Override path to abcdecoder.wasm; defaults to the file bundled in dist/. */
  wasmPath?: string;
}

/** Shared Node factory used by both ESM and CJS entry files. */
export async function createNodeAbcdecoder(
  distDir: string,
  options?: CreateAbcdecoderOptions,
): Promise<Abcdecoder> {
  const wasmPath = options?.wasmPath ?? join(distDir, "abcdecoder.wasm");
  const workerPath = join(distDir, "worker.cjs");
  const env: RuntimeEnvironment = {
    createPort(): WorkerPort {
      const worker = new NodeWorker(workerPath);
      let stopped = false;
      let messageHandler: ((data: unknown) => void) | null = null;
      let attached = false;
      const listener = (data: unknown) => {
        if (messageHandler) messageHandler(data);
      };
      const attach = () => {
        if (!attached && !stopped) {
          worker.on("message", listener);
          attached = true;
        }
      };
      const detach = () => {
        if (attached) {
          worker.removeListener("message", listener);
          attached = false;
        }
      };
      return {
        post(message: WorkerIncoming, transfer?: unknown[]) {
          if (transfer && transfer.length > 0) {
            worker.postMessage(message, transfer as never[]);
          } else {
            worker.postMessage(message);
          }
        },
        terminate() {
          stopped = true;
          detach();
          worker.removeAllListeners("error");
          worker.removeAllListeners("exit");
          void worker.terminate();
        },
        ref() {
          attach();
          worker.ref();
        },
        unref() {
          // Removing our message listener lets Node unref its internal MessagePort
          // so idle SDK instances never keep the host process alive. Only called
          // by SessionRuntime when there are no in-flight messages.
          detach();
          worker.unref();
        },
        setMessageHandler(handler) {
          messageHandler = handler;
          attach();
        },
        setErrorHandler(handler) {
          worker.on("error", (error: Error) => {
            if (!stopped) handler(error);
          });
          worker.on("exit", (code: number) => {
            if (!stopped && code !== 0) {
              handler(new AbcdecoderError("wasm_error", `WASM worker exited (${code})`));
            }
          });
        },
      };
    },
    async loadWasmBytes(): Promise<Uint8Array> {
      try {
        const buffer = readFileSync(wasmPath);
        return new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength).slice();
      } catch (error) {
        throw new AbcdecoderError(
          "wasm_load_failed",
          `Cannot read WASM binary at ${wasmPath}: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
    },
  };
  const runtime = new SessionRuntime(env);
  await runtime.init();
  return new AbcdecoderImpl(runtime);
}
