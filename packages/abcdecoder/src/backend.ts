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

export type TaskState =
  | "idle"
  | "queued"
  | "running"
  | "complete"
  | "failed"
  | "cancelled";

export type Progress = { scanned: number; total: number };

/**
 * Progress/state callback. `onProgress` is invoked on "queued" and "running"
 * transitions (the latter carrying `progress` when available), and on terminal
 * "complete" transitions when a call succeeds.
 */
export interface CallOptions {
  signal?: AbortSignal;
  onProgress?: (state: TaskState, progress?: Progress) => void;
}

export interface OpenSessionOptions extends CallOptions {
  /** Display name used in FileSession and file-type hints; parsing uses magic bytes. */
  name?: string;
}

/**
 * Media query result. Pass `blobUrl: true` to `getMedia` to get a Blob URL backed
 * by zero-copy transferred bytes (skips base64 entirely); default/`false` returns
 * base64. Release Blob URLs with `revokeMediaUrl` (or `URL.revokeObjectURL`).
 */
export type MediaResult =
  | { mime: string; encoding: "base64"; base64: string }
  | { mime: string; encoding: "blob"; url: string };

/**
 * Core abcdecoder capability contract: pure byte-to-model parsing and session
 * queries. Platform concerns (picking files, reading disk paths, Blob/HTTP URLs)
 * live outside this interface in the caller's platform layer.
 */
export interface Abcdecoder {
  /** Open an in-memory HAP, ABC, or resources.index buffer as a parsing session. */
  openSession(
    data: Uint8Array | ArrayBuffer,
    options?: OpenSessionOptions,
  ): Promise<FileSession>;
  listSessions(options?: CallOptions): Promise<FileSession[]>;
  closeSession(session: string, options?: CallOptions): Promise<void>;

  getHap(scope: Scope, options?: CallOptions): Promise<HapDetail>;
  listEntries(
    args: Scope & { query?: string },
    options?: CallOptions,
  ): Promise<Collection<Entry>>;
  getAbc(scope: Scope, options?: CallOptions): Promise<AbcDetail>;
  listModules(
    args: Scope & { query?: string },
    options?: CallOptions,
  ): Promise<Collection<ModuleBrief>>;
  getModule(
    args: Scope & { record: string },
    options?: CallOptions,
  ): Promise<ModuleDetail>;
  getModuleCalls(
    args: Scope & { record: string },
    options?: CallOptions,
  ): Promise<ImportCalls>;
  listMethods(
    args: Scope & { query?: string; record?: string },
    options?: CallOptions,
  ): Promise<Collection<MethodBrief>>;
  getMethod(
    args: Scope & { method: string; view: "asm" | "source" | "debug" },
    options?: CallOptions,
  ): Promise<MethodDetail>;
  search(
    args: Scope & {
      query: string;
      kind: "method" | "string";
      case_sensitive?: boolean;
    },
    options?: CallOptions,
  ): Promise<SearchResult>;
  getChecksum(scope: Scope, options?: CallOptions): Promise<Checksum>;
  listResources(
    args: Scope & { query?: string; type?: string },
    options?: CallOptions,
  ): Promise<ResourceCollection>;
  getResourceMatrix(
    args: Scope & { query?: string; type?: string },
    options?: CallOptions,
  ): Promise<ResourceMatrix>;
  getResource(
    args: Scope & { resource: number },
    options?: CallOptions,
  ): Promise<ResourceDetail>;
  getMedia(
    args: { session: string; entry: number; blobUrl?: boolean },
    options?: CallOptions,
  ): Promise<MediaResult>;

  /** Terminate the internal Worker and release all session byte buffers. */
  dispose(): Promise<void>;
}
