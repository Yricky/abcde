# abcdecoder

TypeScript / WebAssembly SDK for OpenHarmony Ark bytecode (`.abc`), application packages (`.hap`) and `resources.index` files. Supports disassembly, ArkTS / JavaScript source recovery, method & string search, resource inspection, and offline HAP signature verification.

All parsing runs inside a Web Worker (in browsers) or `worker_threads` (in Node.js) via WebAssembly.

## Install / Build from source

`abcdecoder` is currently distributed from source (not yet published to the public npm registry). Build it from the repository's `packages/abcdecoder` directory:

```sh
pnpm install
pnpm build       # builds the Rust WASM module and bundles dist/ + abcdecoder.wasm
pnpm typecheck
```

Then reference it from your project with a local path dependency, for example:

```json
{
  "dependencies": {
    "abcdecoder": "file:../abcde/packages/abcdecoder"
  }
}
```

Or use pnpm `link:` in a workspace/monorepo.

Requirements:
- **Node.js >= 20** for Node usage (uses `node:worker_threads`; ESM and CommonJS entry points and `.d.ts` / `.d.cts` declarations are included).
- **Browser** usage with modern bundlers (Vite, Webpack, Rollup) via the package's `"browser"` export condition (uses Web Workers and resolves `abcdecoder.wasm` as an asset). Requires `wasm32-unknown-unknown` Rust target when building from source.

## Quick start

### Node.js (ESM)

```ts
import { readFileSync } from "node:fs";
import { createAbcdecoder, AbcdecoderError } from "abcdecoder";

const abc = await createAbcdecoder();

// Pass raw bytes to openSession; reading from disk / stdin / HTTP is up to your application.
const session = await abc.openSession(readFileSync("./app.hap"), { name: "app.hap" });

const hap = await abc.getHap({ session: session.id });
console.log("signature check:", hap.verification.status);

const modules = await abc.listModules({ session: session.id });
if (modules.items.length > 0) {
  const detail = await abc.getModule({ session: session.id, record: modules.items[0].name });
  console.log(detail.source_format, detail.source);
}

await abc.closeSession(session.id);
await abc.dispose();
```

### Node.js (CommonJS)

```js
const { createAbcdecoder, AbcdecoderError } = require("abcdecoder");

async function main() {
  const abc = await createAbcdecoder();
  const session = await abc.openSession(Buffer.from(bytes), { name: "sample.abc" });
  const info = await abc.getAbc({ session: session.id });
  console.log(info.version.join("."));
  await abc.closeSession(session.id);
  await abc.dispose();
}
main().catch(console.error);
```

### Browser (Web Worker)

Bundlers that honor the `"browser"` export condition (such as Vite) resolve the browser entry and `.wasm` asset automatically:

```ts
import { createAbcdecoder } from "abcdecoder";

const abc = await createAbcdecoder();
fileInput.onchange = async () => {
  const file = fileInput.files?.[0];
  if (!file) return;
  const bytes = new Uint8Array(await file.arrayBuffer());
  const session = await abc.openSession(bytes, { name: file.name });
  const hap = await abc.getHap({ session: session.id });
  console.log(hap.config);
};
```

If your bundler does not handle the `new URL("./abcdecoder.wasm", import.meta.url)` asset reference inside the package, pass `wasmUrl` explicitly:

```ts
const abc = await createAbcdecoder({ wasmUrl: "/static/abcdecoder.wasm" });
```

## API surface (`Abcdecoder`)

All methods are asynchronous and accept an optional trailing `CallOptions` object (`openSession` options extend `CallOptions`).

- **Session lifecycle**
  - `openSession(data: Uint8Array | ArrayBuffer, options?: OpenSessionOptions): Promise<FileSession>` — detects ABC (`PANDA`), ZIP/HAP (`PK`) and `resources.index` (`Restool`) by magic bytes. `options.name` defaults to `"input.abc"`.
  - `listSessions(options?: CallOptions): Promise<FileSession[]>`
  - `closeSession(session: string, options?: CallOptions): Promise<void>`
  - `dispose(): Promise<void>` — terminates the internal Worker, rejects pending work and releases retained session buffers. Calls made after `dispose` reject with `AbcdecoderError` (`code === "disposed"`).
- **HAP / ABC models & queries** (arguments object includes `session`, plus method-specific fields; multi-ABC HAPs accept `entry` to select the ABC entry)
  - `getHap({ session })` → `HapDetail` (`entry_count`, `config`, `profile`, `certificates`, `sign_blocks`, `code_sign`, `verification`)
  - `listEntries({ session, entry?, query? })` → `Collection<Entry>`
  - `getAbc({ session, entry? })` → `AbcDetail`
  - `listModules({ session, entry?, query? })` → `Collection<ModuleBrief>`
  - `getModule({ session, entry?, record })` → `ModuleDetail` (recovered `source`, `simplified_source`, `source_format`, diagnostics, imports/exports, method list)
  - `getModuleCalls({ session, entry?, record })` → `ImportCalls`
  - `listMethods({ session, entry?, query?, record? })` → `Collection<MethodBrief>`
  - `getMethod({ session, entry?, method, view })` → `MethodDetail` (`view` is `"asm" | "source" | "debug"`)
  - `search({ session, entry?, query, kind, case_sensitive? })` → `SearchResult` (`kind` is `"method" | "string"`)
  - `getChecksum({ session, entry? })` → `Checksum`
  - `listResources({ session, entry?, query?, type? })` → `ResourceCollection`
  - `getResourceMatrix({ session, entry?, query?, type? })` → `ResourceMatrix`
  - `getResource({ session, entry?, resource })` → `ResourceDetail`
  - `getMedia({ session, entry, blobUrl? }, options?)` → `MediaResult`

### Offline HAP signature verification (`getHap().verification`)

`getHap` returns `verification: HapVerification` with an overall status (`"verified" | "failed" | "partial" | "unsigned" | "unsupported" | "not_applicable"`), `summary_text`, `trust_scope_notes`, and four sub-sections:

- `package_integrity`: OpenHarmony 1 MiB chunked package digest compared against the digest embedded in the CMS signature content (`expected_digest_hex`, `computed_digest_hex`, `digest_algorithm`, `chunk_count`).
- `hap_signature`: CMS `SignerInfo` signature verification (RSA PKCS#1 v1.5, RSA-PSS, ECDSA P-256 / P-384), `messageDigest` and `contentType` attribute checks, and X.509 certificate chain signature & validity checks (`chain`, `root_trust`, etc.).
- `profile`: CMS verification of `.p7b` profiles, parsed profile fields, and consistency checks against the HAP (`bundle_name_matches_hap`, `certificate_matches_signer`, `public_key_matches_signer`, validity window).
- `code_sign` on `HapDetail` remains a placeholder for fs-verity page-level Merkle code signing, which is **not** implemented.

Offline verification confirms cryptographic integrity and internal consistency of the package, certificates and profile. It does **not** establish device trust-store root anchoring, CRL/OCSP revocation status, or AppGallery distribution ticket / device allowlist policy. `root_trust` and `trust_scope_notes` describe these boundaries explicitly.

### Media result format (`MediaResult`)

For image entries in HAP (`getMedia` with the archive `entry` name), `getMedia` returns either base64 or a Blob URL, controlled by the `blobUrl` parameter (default `false`):

```ts
export type MediaResult =
  | { mime: string; encoding: "base64"; base64: string }
  | { mime: string; encoding: "blob"; url: string };
```

- **`blobUrl` omitted or `false`**: returns `{ mime, encoding: "base64", base64 }` — JSON-serializable and self-contained.
- **`blobUrl: true`**: the raw image bytes are read from WASM memory without base64 encoding and transferred directly to the main thread as an `ArrayBuffer`, wrapped in a `Blob` and returned as `{ mime, encoding: "blob", url: "blob:..." }` — convenient for `<img>` previews of large images.
- Release Blob URLs with `revokeMediaUrl(url)` (exported from `abcdecoder`) or `URL.revokeObjectURL(url)` when done. In Node, `URL.createObjectURL` returns a `blob:nodedata:...` URL readable via `fetch` in the same process.

## Options, cancellation and progress

Every method accepts an optional trailing `CallOptions`:

```ts
type Progress = { scanned: number; total: number };
type TaskState = "idle" | "queued" | "running" | "complete" | "failed" | "cancelled";
interface CallOptions {
  signal?: AbortSignal;
  onProgress?: (state: TaskState, progress?: Progress) => void;
}
```

- Requests are queued FIFO on a single Worker. Aborting a task that is still **queued** removes only that task.
- Aborting the **currently running** task terminates and recreates the Worker immediately. The aborted task rejects with `AbcdecoderError` (`code === "cancelled"`), while other queued tasks continue.
- Because the runtime retains a copy of the input bytes for each open session, still-open sessions are **automatically restored with their original session IDs** on the new Worker before subsequent requests run.
- Idle Worker threads are `unref()`'d in Node.js, so CLI scripts exit naturally once outstanding calls settle.

## Errors

All failures reject with `AbcdecoderError` (`instanceof AbcdecoderError` works, or inspect `.code`):

- `error.code`: stable error code such as `"cancelled"`, `"unsupported"`, `"invalid_request"`, `"not_found"`, `"source_changed"`, `"disposed"`.
- `error.message`: human-readable description.

## License

Apache-2.0
