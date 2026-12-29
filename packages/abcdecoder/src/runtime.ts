import type {
  Abcdecoder,
  CallOptions,
  MediaResult,
  OpenSessionOptions,
  Progress,
} from "./backend";
import { AbcdecoderError } from "./errors";
import { bytesToBase64 } from "./media";
import type { WasmEnvelope, WorkerIncoming, WorkerOutgoing } from "./protocol";
import type {
  AbcDetail,
  Checksum,
  Collection,
  Entry,
  FileSession,
  HapDetail,
  ImportCalls,
  MethodBrief,
  MethodDetail,
  ModuleBrief,
  ModuleDetail,
  ResourceCollection,
  ResourceDetail,
  ResourceMatrix,
  Scope,
  SearchResult,
} from "./types";

class WorkerResetError extends Error {}

export interface WorkerPort {
  post(message: WorkerIncoming, transfer?: unknown[]): void;
  terminate(): void;
  ref?(): void;
  unref?(): void;
  setMessageHandler(handler: (data: unknown) => void): void;
  setErrorHandler(handler: (error: Error) => void): void;
}

export interface RuntimeEnvironment {
  createPort(): WorkerPort;
  loadWasmBytes(): Promise<Uint8Array>;
}

type ActiveWorker = {
  port: WorkerPort;
  ready: Promise<void>;
  loadedSessions: Set<string>;
};

type RawReply = { envelope: WasmEnvelope; binary?: ArrayBuffer };

type Job = {
  kind: "open" | "call" | "media";
  name?: string;
  entry?: number;
  data?: Uint8Array;
  request?: Record<string, unknown>;
  session?: string;
  signal: AbortSignal;
  update: ProgressCb;
  resolve: (value: unknown) => void;
  reject: (reason: unknown) => void;
  settled: boolean;
  onAbort: () => void;
};
type ProgressCb = NonNullable<CallOptions["onProgress"]>;

const CANCELLED_MESSAGE = "操作已取消";

export class SessionRuntime {
  private worker: ActiveWorker | null = null;
  private wasmBytes: Uint8Array | null = null;
  private readonly sessionInputs = new Map<
    string,
    { name: string; data: Uint8Array }
  >();
  private readonly queue: Job[] = [];
  private readonly inflight = new Map<
    number,
    {
      resolve: (reply: RawReply) => void;
      reject: (error: Error) => void;
    }
  >();
  private readonly progressListeners = new Map<
    number,
    (progress: Progress) => void
  >();
  private nextTaskId = 1;
  private pumping = false;
  private activeJob: Job | null = null;
  private disposed = false;

  constructor(private readonly env: RuntimeEnvironment) {}

  async init(): Promise<void> {
    await this.ensureWorker();
    this.worker?.port.unref?.();
  }

  private assertNotDisposed() {
    if (this.disposed) {
      throw new AbcdecoderError("disposed", "abcdecoder instance has been disposed");
    }
  }

  private async ensureWorker(): Promise<ActiveWorker> {
    this.assertNotDisposed();
    for (let attempt = 0; attempt < 3; attempt++) {
      if (!this.worker) {
        this.worker = await this.createWorkerState();
      }
      const state = this.worker;
      try {
        await state.ready;
        if (this.worker === state) return state;
      } catch (error) {
        if (this.worker === state) {
          this.destroyWorker(
            error instanceof Error ? error : new Error(String(error)),
          );
        }
        throw error;
      }
    }
    throw new AbcdecoderError("wasm_error", "WASM worker initialization unstable");
  }

  private async createWorkerState(): Promise<ActiveWorker> {
    if (!this.wasmBytes) this.wasmBytes = await this.env.loadWasmBytes();
    const port = this.env.createPort();
    port.ref?.();
    let readyResolve!: () => void;
    let readyReject!: (error: Error) => void;
    const ready = new Promise<void>((resolve, reject) => {
      readyResolve = resolve;
      readyReject = reject;
    });
    const state: ActiveWorker = {
      port,
      ready,
      loadedSessions: new Set<string>(),
    };
    port.setMessageHandler((data) => {
      const message = data as WorkerOutgoing;
      if (message.kind === "ready") {
        if (message.ok) readyResolve();
        else {
          readyReject(new AbcdecoderError("wasm_init_failed", message.error));
        }
        return;
      }
      if (message.kind === "progress") {
        this.progressListeners.get(message.taskId)?.({
          scanned: message.scanned,
          total: message.total,
        });
        return;
      }
      const pending = this.inflight.get(message.taskId);
      if (pending) {
        this.inflight.delete(message.taskId);
        pending.resolve({ envelope: message.envelope, binary: message.binary });
      }
    });
    port.setErrorHandler((error) => {
      readyReject(error);
      if (this.worker === state) this.destroyWorker(error);
    });
    const copy = this.wasmBytes.slice();
    port.post({ kind: "init", taskId: 0, wasm: copy.buffer }, [copy.buffer]);
    return state;
  }

  private destroyWorker(error: Error) {
    const state = this.worker;
    this.worker = null;
    if (state) state.port.terminate();
    for (const [, pending] of this.inflight) pending.reject(error);
    this.inflight.clear();
    this.progressListeners.clear();
  }

  private async postRaw(
    build: (taskId: number) => WorkerIncoming,
    transfer: unknown[] = [],
    onProgress?: (progress: Progress) => void,
  ): Promise<RawReply> {
    const state = await this.ensureWorker();
    if (this.worker !== state) return this.postRaw(build, transfer, onProgress);
    const taskId = this.nextTaskId++;
    return new Promise<RawReply>((resolve, reject) => {
      this.inflight.set(taskId, { resolve, reject });
      if (onProgress) this.progressListeners.set(taskId, onProgress);
      state.port.post(build(taskId), transfer);
    }).finally(() => {
      this.progressListeners.delete(taskId);
    });
  }

  private async postCall(
    request: Record<string, unknown>,
    onProgress?: (progress: Progress) => void,
  ): Promise<WasmEnvelope> {
    return (
      await this.postRaw(
        (taskId) => ({ kind: "call", taskId, request }),
        [],
        onProgress,
      )
    ).envelope;
  }

  private async postOpen(
    meta: { name: string; id?: string },
    data: ArrayBuffer,
  ): Promise<WasmEnvelope> {
    return (
      await this.postRaw(
        (taskId) => ({ kind: "open", taskId, meta, data }),
        [data],
      )
    ).envelope;
  }

  private async postMediaRaw(
    session: string,
    entry: number,
  ): Promise<RawReply> {
    return this.postRaw((taskId) => ({ kind: "media", taskId, session, entry }));
  }

  private async ensureSessionLoaded(session: string): Promise<void> {
    for (let attempt = 0; attempt < 3; attempt++) {
      const input = this.sessionInputs.get(session);
      if (!input) return;
      const state = await this.ensureWorker();
      if (state.loadedSessions.has(session)) return;
      if (this.worker !== state) continue;
      const data = input.data.slice();
      const envelope = await this.postOpen(
        { name: input.name, id: session },
        data.buffer,
      );
      if (!envelope.ok) {
        throw new AbcdecoderError(envelope.error.code, envelope.error.message);
      }
      if (this.worker !== state) continue;
      state.loadedSessions.add(session);
      return;
    }
    throw new WorkerResetError("worker restarted while restoring session");
  }

  private unwrap(envelope: WasmEnvelope): unknown {
    if (envelope.ok) return envelope.result;
    throw new AbcdecoderError(envelope.error.code, envelope.error.message);
  }

  private forgetSession(session: string) {
    this.sessionInputs.delete(session);
    this.worker?.loadedSessions.delete(session);
  }

  private static finishJob(
    job: Job,
    error: unknown,
    value?: unknown,
  ) {
    if (job.settled) return;
    job.settled = true;
    job.signal.removeEventListener("abort", job.onAbort);
    if (error !== undefined) job.reject(error);
    else job.resolve(value);
  }

  private async executeJob(job: Job): Promise<unknown> {
    if (job.kind === "media") {
      if (job.session) await this.ensureSessionLoaded(job.session);
      if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
      job.update("running");
      const reply = await this.postMediaRaw(job.session!, job.entry!);
      if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
      const env = this.unwrap(reply.envelope) as { mime: string };
      const bytes = reply.binary ? new Uint8Array(reply.binary) : new Uint8Array(0);
      return { mime: env.mime, bytes };
    }

    if (job.kind === "open") {
      job.update("queued");
      if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
      job.update("running");
      const copy = job.data!.slice();
      const envelope = await this.postOpen({ name: job.name! }, copy.buffer);
      if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
      const session = this.unwrap(envelope) as FileSession;
      this.sessionInputs.set(session.id, { name: job.name!, data: job.data! });
      this.worker?.loadedSessions.add(session.id);
      return session;
    }

    if (job.session) await this.ensureSessionLoaded(job.session);
    if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
    job.update("running");
    const envelope = await this.postCall(
      job.request!,
      (progress) => job.update("running", progress),
    );
    if (job.signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
    const result = this.unwrap(envelope);
    if (job.request!.operation === "close" && job.session) {
      this.forgetSession(job.session);
    }
    return result;
  }

  private async pump(): Promise<void> {
    if (this.pumping) return;
    this.pumping = true;
    try {
      while (this.queue.length > 0) {
        const job = this.queue.shift()!;
        this.activeJob = job;
        try {
          if (job.signal.aborted) {
            throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
          }
          const result = await this.executeJob(job);
          SessionRuntime.finishJob(job, undefined, result);
        } catch (error) {
          if (job.signal.aborted || error instanceof WorkerResetError) {
            SessionRuntime.finishJob(
              job,
              new AbcdecoderError("cancelled", CANCELLED_MESSAGE),
            );
          } else {
            SessionRuntime.finishJob(job, error);
          }
        } finally {
          this.activeJob = null;
        }
      }
    } finally {
      this.pumping = false;
      this.worker?.port.unref?.();
    }
  }

  private enqueue(job: Omit<Job, "settled" | "onAbort" | "resolve" | "reject">): Promise<unknown> {
    return new Promise<unknown>((resolve, reject) => {
      if (this.disposed) {
        reject(new AbcdecoderError("disposed", "abcdecoder instance has been disposed"));
        return;
      }
      const full: Job = {
        ...job,
        resolve,
        reject,
        settled: false,
        onAbort: () => {},
      };
      full.onAbort = () => {
        if (full.settled) return;
        const index = this.queue.indexOf(full);
        if (index >= 0) {
          this.queue.splice(index, 1);
          SessionRuntime.finishJob(
            full,
            new AbcdecoderError("cancelled", CANCELLED_MESSAGE),
          );
          return;
        }
        if (this.activeJob === full) {
          this.destroyWorker(new WorkerResetError("worker terminated on cancel"));
        }
      };
      if (full.signal.aborted) {
        SessionRuntime.finishJob(
          full,
          new AbcdecoderError("cancelled", CANCELLED_MESSAGE),
        );
        return;
      }
      full.signal.addEventListener("abort", full.onAbort, { once: true });
      this.worker?.port.ref?.();
      this.queue.push(full);
      void this.pump();
    });
  }

  private async runJob<T>(
    spec: Omit<Job, "signal" | "update" | "settled" | "onAbort" | "resolve" | "reject">,
    options?: CallOptions,
  ): Promise<T> {
    this.assertNotDisposed();
    const signal = options?.signal ?? new AbortController().signal;
    const update: ProgressCb = options?.onProgress ?? (() => {});
    try {
      const result = await this.enqueue({ ...spec, signal, update });
      options?.onProgress?.("complete", undefined);
      return result as T;
    } catch (error) {
      if (signal.aborted) throw new AbcdecoderError("cancelled", CANCELLED_MESSAGE);
      if (error instanceof AbcdecoderError) throw error;
      throw new AbcdecoderError(
        "request_failed",
        error instanceof Error ? error.message : String(error),
      );
    }
  }

  async openSession(
    data: Uint8Array | ArrayBuffer,
    options?: OpenSessionOptions,
  ): Promise<FileSession> {
    const retained =
      data instanceof Uint8Array ? new Uint8Array(data) : new Uint8Array(data.slice(0));
    const name = options?.name?.trim() || "input.abc";
    return this.runJob<FileSession>({ kind: "open", name, data: retained }, options);
  }

  async call<T>(
    operation: string,
    args: Record<string, unknown>,
    options?: CallOptions,
  ): Promise<T> {
    const sessionValue = args.session;
    const session =
      typeof sessionValue === "string" && sessionValue ? sessionValue : undefined;
    const request: Record<string, unknown> = { operation, ...args };
    if (operation === "hap" && request.now_unix === undefined) {
      request.now_unix = Math.floor(Date.now() / 1000);
    }
    return this.runJob<T>(
      { kind: "call", request, session },
      options,
    );
  }

  async mediaBytes(
    session: string,
    entry: number,
    options?: CallOptions,
  ): Promise<{ mime: string; bytes: Uint8Array }> {
    return this.runJob<{ mime: string; bytes: Uint8Array }>(
      { kind: "media", session, entry },
      options,
    );
  }

  async dispose(): Promise<void> {
    if (this.disposed) return;
    this.disposed = true;
    const error = new AbcdecoderError("cancelled", "disposed");
    while (this.queue.length > 0) {
      const job = this.queue.shift()!;
      SessionRuntime.finishJob(job, error);
    }
    this.destroyWorker(error);
    this.sessionInputs.clear();
    this.wasmBytes = null;
  }
}

export class AbcdecoderImpl implements Abcdecoder {
  constructor(private readonly runtime: SessionRuntime) {}

  openSession(data: Uint8Array | ArrayBuffer, options?: OpenSessionOptions) {
    return this.runtime.openSession(data, options);
  }
  listSessions(options?: CallOptions) {
    return this.runtime.call<FileSession[]>("sessions", {}, options);
  }
  closeSession(session: string, options?: CallOptions) {
    return this.runtime.call<void>("close", { session }, options);
  }
  getHap(scope: Scope, options?: CallOptions) {
    return this.runtime.call<HapDetail>("hap", { ...scope }, options);
  }
  listEntries(args: Scope & { query?: string }, options?: CallOptions) {
    return this.runtime.call<Collection<Entry>>("entries", { ...args }, options);
  }
  getAbc(scope: Scope, options?: CallOptions) {
    return this.runtime.call<AbcDetail>("abc", { ...scope }, options);
  }
  listModules(args: Scope & { query?: string }, options?: CallOptions) {
    return this.runtime.call<Collection<ModuleBrief>>("modules", { ...args }, options);
  }
  getModule(args: Scope & { record: string }, options?: CallOptions) {
    return this.runtime.call<ModuleDetail>("module", { ...args }, options);
  }
  getModuleCalls(args: Scope & { record: string }, options?: CallOptions) {
    return this.runtime.call<ImportCalls>("module_calls", { ...args }, options);
  }
  listMethods(args: Scope & { query?: string; record?: string }, options?: CallOptions) {
    return this.runtime.call<Collection<MethodBrief>>("methods", { ...args }, options);
  }
  getMethod(
    args: Scope & { method: string; view: "asm" | "source" | "debug" },
    options?: CallOptions,
  ) {
    return this.runtime.call<MethodDetail>("method", { ...args }, options);
  }
  search(
    args: Scope & { query: string; kind: "method" | "string"; case_sensitive?: boolean },
    options?: CallOptions,
  ) {
    return this.runtime.call<SearchResult>("search", { ...args }, options);
  }
  getChecksum(scope: Scope, options?: CallOptions) {
    return this.runtime.call<Checksum>("checksum", { ...scope }, options);
  }
  listResources(args: Scope & { query?: string; type?: string }, options?: CallOptions) {
    return this.runtime.call<ResourceCollection>("resources", { ...args }, options);
  }
  getResourceMatrix(args: Scope & { query?: string; type?: string }, options?: CallOptions) {
    return this.runtime.call<ResourceMatrix>("resource_matrix", { ...args }, options);
  }
  getResource(args: Scope & { resource: number }, options?: CallOptions) {
    return this.runtime.call<ResourceDetail>("resource", { ...args }, options);
  }
  async getMedia(
    args: { session: string; entry: number; blobUrl?: boolean },
    options?: CallOptions,
  ): Promise<MediaResult> {
    const { mime, bytes } = await this.runtime.mediaBytes(args.session, args.entry, options);
    if (
      args.blobUrl === true &&
      typeof URL !== "undefined" &&
      typeof URL.createObjectURL === "function"
    ) {
      const url = URL.createObjectURL(
        new Blob([bytes.buffer as ArrayBuffer], { type: mime }),
      );
      return { mime, encoding: "blob", url };
    }
    return { mime, encoding: "base64", base64: bytesToBase64(bytes) };
  }

  async dispose(): Promise<void> {
    await this.runtime.dispose();
  }
}
