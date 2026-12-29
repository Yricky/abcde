import type { WasmEnvelope, WorkerIncoming, WorkerOutgoing } from "./protocol";

interface WasmExports {
  memory: { buffer: ArrayBuffer };
  wasm_alloc(len: number): number;
  wasm_dealloc(ptr: number, len: number): void;
  wasm_result_len(): number;
  wasm_call(ptr: number, len: number): number;
  wasm_open(
    metaPtr: number,
    metaLen: number,
    dataPtr: number,
    dataLen: number,
  ): number;
  wasm_media(reqPtr: number, reqLen: number): number;
  wasm_media_ptr(): number;
  wasm_media_len(): number;
}

type PostFn = (message: WorkerOutgoing, transfer?: unknown[]) => void;

type RunResult = { envelope: WasmEnvelope; binary?: ArrayBuffer };

export function createWorkerRuntime(
  post: PostFn,
): (message: WorkerIncoming) => Promise<void> {
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let exportsRef: WasmExports | null = null;
  let initError = "WASM module is not initialized";
  let readyPromise: Promise<void> | null = null;
  let currentTaskId = 0;
  let lastProgressAt = 0;

  function onProgress(scanned: number, total: number) {
    if (currentTaskId === 0) return;
    const now = performance.now();
    if (now - lastProgressAt < 40 && scanned !== total) return;
    lastProgressAt = now;
    post({ kind: "progress", taskId: currentTaskId, scanned, total });
  }

  function readEnvelope(ptr: number): WasmEnvelope {
    const e = exportsRef!;
    const len = e.wasm_result_len();
    const bytes = new Uint8Array(e.memory.buffer, ptr, len).slice();
    return JSON.parse(decoder.decode(bytes)) as WasmEnvelope;
  }

  function withWasmBytes<T>(
    bytes: Uint8Array,
    body: (ptr: number, len: number) => T,
  ): T {
    const e = exportsRef!;
    const ptr = e.wasm_alloc(bytes.byteLength);
    try {
      if (bytes.byteLength > 0) {
        new Uint8Array(e.memory.buffer, ptr, bytes.byteLength).set(bytes);
      }
      return body(ptr, bytes.byteLength);
    } finally {
      e.wasm_dealloc(ptr, bytes.byteLength);
    }
  }

  function runRequest(
    message: Exclude<WorkerIncoming, { kind: "init" }>,
  ): RunResult {
    const e = exportsRef!;
    if (message.kind === "open") {
      const envelope = withWasmBytes(
        encoder.encode(JSON.stringify(message.meta)),
        (metaPtr, metaLen) =>
          withWasmBytes(
            new Uint8Array(message.data),
            (dataPtr, dataLen) =>
              readEnvelope(
                e.wasm_open(metaPtr, metaLen, dataPtr, dataLen),
              ),
          ),
      );
      return { envelope };
    }
    if (message.kind === "media") {
      return withWasmBytes(
        encoder.encode(
          JSON.stringify({ session: message.session, entry: message.entry }),
        ),
        (ptr, len) => {
          const envelopePtr = e.wasm_media(ptr, len);
          const envelope = readEnvelope(envelopePtr);
          if (!envelope.ok) return { envelope };
          // Copy raw media bytes out of linear memory before any further WASM call.
          const mediaLen = e.wasm_media_len();
          const mediaPtr = e.wasm_media_ptr();
          const raw = new Uint8Array(e.memory.buffer, mediaPtr, mediaLen).slice();
          return { envelope, binary: raw.buffer };
        },
      );
    }
    const envelope = withWasmBytes(
      encoder.encode(JSON.stringify(message.request)),
      (ptr, len) => readEnvelope(e.wasm_call(ptr, len)),
    );
    return { envelope };
  }

  return async (message: WorkerIncoming) => {
    if (message.kind === "init") {
      readyPromise = (async () => {
        try {
          const imports = { env: { abcde_progress: onProgress } };
          const { instance } = await WebAssembly.instantiate(
            message.wasm,
            imports,
          );
          exportsRef = instance.exports as unknown as WasmExports;
          post({ kind: "ready", taskId: message.taskId, ok: true });
        } catch (error) {
          initError = error instanceof Error ? error.message : String(error);
          post({
            kind: "ready",
            taskId: message.taskId,
            ok: false,
            error: initError,
          });
        }
      })();
      await readyPromise;
      return;
    }

    await readyPromise;
    if (!exportsRef) {
      post({
        kind: "result",
        taskId: message.taskId,
        envelope: {
          ok: false,
          error: { code: "wasm_init_failed", message: initError },
        },
      });
      return;
    }
    currentTaskId = message.taskId;
    try {
      const result = runRequest(message);
      const out: WorkerOutgoing = {
        kind: "result",
        taskId: message.taskId,
        envelope: result.envelope,
      };
      if (result.binary && result.binary.byteLength > 0) {
        out.binary = result.binary;
        post(out, [result.binary]);
      } else {
        post(out);
      }
    } catch (error) {
      post({
        kind: "result",
        taskId: message.taskId,
        envelope: {
          ok: false,
          error: {
            code: "wasm_runtime_error",
            message: error instanceof Error ? error.message : String(error),
          },
        },
      });
    } finally {
      currentTaskId = 0;
    }
  };
}
