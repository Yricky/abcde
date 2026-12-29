export type WasmErrorBody = { code: string; message: string };

export type WasmEnvelope =
  | { ok: true; result: unknown }
  | { ok: false; error: WasmErrorBody };

export type WorkerIncoming =
  | { kind: "init"; taskId: number; wasm: ArrayBuffer }
  | {
      kind: "open";
      taskId: number;
      meta: { name: string; id?: string };
      data: ArrayBuffer;
    }
  | { kind: "call"; taskId: number; request: Record<string, unknown> }
  | { kind: "media"; taskId: number; session: string; entry: number };

export type WorkerOutgoing =
  | { kind: "ready"; taskId: number; ok: true }
  | { kind: "ready"; taskId: number; ok: false; error: string }
  | { kind: "progress"; taskId: number; scanned: number; total: number }
  | {
      kind: "result";
      taskId: number;
      envelope: WasmEnvelope;
      binary?: ArrayBuffer;
    };
