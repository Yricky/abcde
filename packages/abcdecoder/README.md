# abcdecoder

OpenHarmony Ark bytecode (ABC / HAP) and `resources.index` parsing, disassembly and source recovery SDK powered by WebAssembly. Exposes one pure core TypeScript interface, `Abcdecoder`, implemented by WASM running in a Worker.

## Install

```sh
npm install abcdecoder
# or
pnpm add abcdecoder
```

Requires **Node.js >= 20** for server/CLI usage (runs WASM inside `node:worker_threads` via a CommonJS worker bundled in the package). In browsers with modern bundlers (Vite, Webpack, Rollup — via the package's `"browser"` export condition), runs WASM inside a Web Worker.

## Quick start

### Node.js (ESM)

```ts
import { readFileSync } from "node:fs";
import { createAbcdecoder, AbcdecoderError } from "abcdecoder";

const abc = await createAbcdecoder();

// Byte buffers become parsing sessions through core `openSession`.
// Reading from disk / stdin / HTTP is the caller's platform concern.
const session = await abc.openSession(readFileSync("./app.hap"), { name: "app.hap" });

const hap = await abc.getHap({ session: session.id });
const modules = await abc.listModules({ session: session.id });
const detail = await abc.getModule({ session: session.id, record: modules.items[0].name });
console.log(detail.source_format, detail.source);

await abc.closeSession(session.id);
```

### Node.js (CommonJS)

```js
const { createAbcdecoder, AbcdecoderError } = require("abcdecoder");

async function main() {
  const abc = await createAbcdecoder();
  const session = await abc.openSession(Buffer.from(bytes), { name: "sample.abc" });
  const info = await abc.getAbc({ session: session.id });
  console.log(info.version.join("."));
}
main().catch(console.error);
```

### Browser (Web Worker)

Bundlers resolve the `"browser"` export condition automatically:

```ts
import { createAbcdecoder } from "abcdecoder";

const abc = await createAbcdecoder();
fileInput.onchange = async () => {
  const file = fileInput.files?.[0];
  if (!file) return;
  const bytes = new Uint8Array(await file.arrayBuffer());
  const session = await abc.openSession(bytes, { name: file.name });
  // Use abc.getHap / abc.getAbc / abc.listModules / ... to build UI models.
};
```

If your bundler does not handle the `new URL("./abcdecoder.wasm", import.meta.url)` asset reference inside the package, pass `wasmUrl` explicitly:

```ts
const abc = await createAbcdecoder({ wasmUrl: "https://example.com/static/abcdecoder.wasm" });
```

## API surface (`Abcdecoder`)

Core parsing and session methods only. Platform operations (file pickers, disk path opening, HTTP URLs) are intentionally **not** part of this interface.

- **Session lifecycle**
  - `openSession(data: Uint8Array | ArrayBuffer, options?: OpenSessionOptions): Promise<FileSession>` — magic-byte detection of ABC (`PANDA`), ZIP/HAP (`PK`) and `resources.index` (`Restool`). `options.name` defaults to `"input.abc"`.
  - `listSessions(options?: CallOptions): Promise<FileSession[]>`
  - `closeSession(session: string, options?: CallOptions): Promise<void>`
  - `dispose(): Promise<void>` — terminates the internal Worker, rejects pending work and releases all retained session byte buffers. Subsequent calls reject with `AbcdecoderError` (`code === "disposed"`).
- **HAP / ABC models & queries** (all take `(args, options?: CallOptions)`)
  - `getHap(scope)` → `HapDetail` (`entry_count`, `config`, `profile`, `certificates`, `sign_blocks`, …)
  - `listEntries({ session, entry?, query? })` → `Collection<Entry>`
  - `getAbc(scope)` → `AbcDetail`
  - `listModules({ session, entry?, query? })` → `Collection<ModuleBrief>`
  - `getModule({ session, entry?, record })` → `ModuleDetail` (recovered `source`, `simplified_source`, `source_format`, diagnostics, imports/exports, method list)
  - `getModuleCalls({ session, entry?, record })` → `ImportCalls`
  - `listMethods({ session, entry?, query?, record? })` → `Collection<MethodBrief>`
  - `getMethod({ session, entry?, method, view: "asm" | "source" | "debug" })` → `MethodDetail`
  - `search({ session, entry?, query, kind: "method" | "string", case_sensitive? })` → `SearchResult`
  - `getChecksum(scope)` → `Checksum`
  - `listResources({ session, entry?, query?, type? })` → `ResourceCollection`
  - `getResourceMatrix({ session, entry?, query?, type? })` → `ResourceMatrix`
  - `getResource({ session, entry?, resource })` → `ResourceDetail`
  - `getMedia({ session, entry, blobUrl? }, options?)` → `MediaResult` (see below)

## Media result format controlled by `blobUrl` (`MediaResult`)

For HAP image entries (PNG, JPEG, GIF, WebP, SVG), `getMedia` returns either a Blob URL or base64, chosen **explicitly by the `blobUrl` parameter** (`boolean`, default `false`):

```ts
export type MediaResult =
  | { mime: string; encoding: "base64"; base64: string }
  | { mime: string; encoding: "blob"; url: string };
```

- **`blobUrl` omitted or `false`**: returns `{ mime, encoding: "base64", base64 }` — JSON-serializable, no Blob URL lifecycle to manage (regardless of media size).
- **`blobUrl: true`**: Rust skips base64 entirely (`wasm_media` C ABI side buffer); Worker reads raw bytes and **transfers the `ArrayBuffer` with zero copy** to the main thread, which wraps it in a `Blob` and returns `{ mime, encoding: "blob", url: "blob:..." }`. No Rust base64 encoding, no cross-thread multi-megabyte base64 string, and no main-thread `atob` decode — ideal for UI image previews of any size.
- Release returned Blob URLs with `revokeMediaUrl(url)` (exported from `abcdecoder`) or `URL.revokeObjectURL(url)` once you are done with them. In Node, `URL.createObjectURL` produces a `blob:nodedata:...` URL usable with `fetch(url)` inside the same process.

## Options, cancellation and progress

Every method accepts an optional trailing `CallOptions` (`openSession` accepts `OpenSessionOptions extends CallOptions`):

```ts
type Progress = { scanned: number; total: number };
type TaskState = "idle" | "queued" | "running" | "complete" | "failed" | "cancelled";
interface CallOptions {
  signal?: AbortSignal;
  onProgress?: (state: TaskState, progress?: Progress) => void;
}
```

- Tasks are queued FIFO onto a single Worker. Aborting a task that is still **queued** removes only that task.
- Aborting the **currently executing** task terminates and recreates the Worker immediately. The failed task rejects with `AbcdecoderError` (`code === "cancelled"`), while other queued tasks continue.
- Because the runtime retains a copy of the bytes for every session opened through `openSession`, any still-open session is **automatically restored with its original session ID** on the new Worker before the next query executes.
- Idle Worker threads are unreferenced in Node (`worker.unref()`), so scripts exit naturally once outstanding calls settle.

## Errors

All failures reject with `AbcdecoderError` (`instanceof AbcdecoderError` works, or check `.code`):

- `error.code`: stable error code (for example `"cancelled"`, `"unsupported"`, `"invalid_request"`, `"not_found"`, `"unsupported_lazy_module_requests"`).
- `error.message`: human-readable message.

## License

Apache-2.0
