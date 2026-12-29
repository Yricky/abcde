import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const pkgDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(pkgDir, "../..");
const tsBin = path.join(pkgDir, "node_modules/typescript/bin/tsc");

const tmpRoot = mkdtempSync(path.join(os.tmpdir(), "abcdecoder-sdk-test-"));
console.log("Test workspace:", tmpRoot);

// 1. npm pack into an isolated directory (never touches public npm).
const packOut = execFileSync(
  "npm",
  ["pack", "--pack-destination", tmpRoot, "--json"],
  { cwd: pkgDir, encoding: "utf8" },
);
const packInfo = JSON.parse(packOut);
const tarball = path.join(tmpRoot, packInfo[0].filename);
const packedFiles = execFileSync("tar", ["-tzf", tarball], { encoding: "utf8" })
  .split("\n")
  .map((line) => line.trim())
  .filter(Boolean);
console.log(`Packed ${path.basename(tarball)} (${packedFiles.length} files)`);
for (const required of [
  "package/dist/index.js",
  "package/dist/index.cjs",
  "package/dist/index.d.ts",
  "package/dist/index.d.cts",
  "package/dist/browser.js",
  "package/dist/browser.d.ts",
  "package/dist/browser-worker.js",
  "package/dist/worker.cjs",
  "package/dist/abcdecoder.wasm",
  "package/package.json",
  "package/README.md",
  "package/LICENSE",
]) {
  assert(packedFiles.includes(required), `npm tarball missing ${required}`);
}
for (const bad of ["package/src", "package/scripts", "package/test", "package/node_modules"]) {
  assert(
    !packedFiles.some((f) => f.startsWith(bad)),
    `npm tarball must not include ${bad}`,
  );
}

// 2. Build shared fixture files (ABC + HAP with PNG entry).
const fixturesDir = path.join(tmpRoot, "fixtures");
mkdirSync(fixturesDir, { recursive: true });
const lazyAbcSrc = path.join(repoRoot, "rust/cli/tests/fixtures/lazy-import.abc");
const sendableAbcSrc = path.join(
  repoRoot,
  "rust/core/tests/fixtures/sendable/fieldless-o2.abc",
);
copyFileSync(lazyAbcSrc, path.join(fixturesDir, "lazy-import.abc"));
copyFileSync(sendableAbcSrc, path.join(fixturesDir, "sendable.abc"));

execFileSync("python3", [
  "-c",
  `import sys, zipfile, base64
hap, abc1, abc2 = sys.argv[1], sys.argv[2], sys.argv[3]
png = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/p9sAAAAASUVORK5CYII=")
manifest = {"app":{"bundleName":"com.example.sdk","icon":"","label":"SdkSample","versionName":"1","versionCode":1},"module":{"name":"entry","type":"entry","deviceTypes":["phone"],"deliveryWithInstall":True,"installationFree":False}}
with zipfile.ZipFile(hap, "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("module.json", __import__("json").dumps(manifest))
    z.write(abc1, "ets/modules.abc")
    z.write(abc2, "ets/other.abc")
    z.writestr("resources/base/media/icon.png", png)
    z.writestr("resources/base/media/big.png", b"\\x89PNG\\r\\n\\x1a\\n" + b"A" * (300 * 1024))
`,
  path.join(fixturesDir, "sample.hap"),
  lazyAbcSrc,
  sendableAbcSrc,
]);

// Also generate real OpenSSL-signed HAPs for Node WASM signature verification tests.
execFileSync("python3", [
  path.join(repoRoot, "web/scripts/signed_hap_fixture.py"),
  "--out", path.join(fixturesDir, "signed-node.hap"),
  "--work", path.join(fixturesDir, "work-signed"),
  "--abc", sendableAbcSrc,
  "--bundle", "com.node.signed",
], { stdio: "inherit" });
execFileSync("python3", [
  path.join(repoRoot, "web/scripts/signed_hap_fixture.py"),
  "--out", path.join(fixturesDir, "tampered-node.hap"),
  "--work", path.join(fixturesDir, "work-tampered"),
  "--abc", sendableAbcSrc,
  "--bundle", "com.node.signed",
  "--tamper",
], { stdio: "inherit" });

// 3. Install tarball with npm in an isolated consumer project (offline).
const consumerDir = path.join(tmpRoot, "consumer");
mkdirSync(consumerDir, { recursive: true });
writeFileSync(
  path.join(consumerDir, "package.json"),
  JSON.stringify({ name: "consumer-check", version: "1.0.0", private: true, type: "module" }, null, 2),
);
execFileSync(
  "npm",
  ["install", tarball, "--no-audit", "--no-fund", "--offline", "--ignore-scripts"],
  { cwd: consumerDir, stdio: "inherit" },
);

const sharedChecksSource = `
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import path from "node:path";

const root = process.env.ABCDECODER_FIXTURES;
export async function runSuite(createAbcdecoder, AbcdecoderError, label) {
  const abc = await createAbcdecoder();
  assert.equal(typeof abc.openSession, "function", label + ": openSession missing");
  for (const forbidden of ["platform", "openPath", "openFile", "mediaUrl", "getStartup", "kind"]) {
    assert(!(forbidden in abc), label + ": core Abcdecoder must not expose platform field " + forbidden);
  }

  // 1. ABC session + model queries + progress callback states.
  const states = [];
  const abcBytes = readFileSync(path.join(root, "lazy-import.abc"));
  const s = await abc.openSession(abcBytes, {
    name: "lazy-import.abc",
    onProgress: (state) => states.push(state),
  });
  assert.equal(s.kind, "abc");
  assert(states.includes("running"), "expected running progress state, got " + states.join(","));
  assert(states.includes("complete"), "expected complete progress state");

  const info = await abc.getAbc({ session: s.id });
  assert.equal(info.version.join("."), "13.0.1.0");
  const mods = await abc.listModules({ session: s.id });
  assert(mods.total >= 1);
  const detail = await abc.getModule({ session: s.id, record: "&lazy_probe&1" });
  assert(detail.source && detail.source.includes("import lazy"), "lazy module source missing");
  assert(typeof detail.simplified_source === "string");
  const calls = await abc.getModuleCalls({ session: s.id, record: "&lazy_probe&1" });
  assert(typeof calls.total === "number");
  const methods = await abc.listMethods({ session: s.id });
  assert(methods.total > 0);
  const firstMethod = methods.items.find((m) => !m.no_code) ?? methods.items[0];
  const method = await abc.getMethod({ session: s.id, method: String(firstMethod.offset), view: "asm" });
  assert(typeof method.text === "string" && method.text.length > 0);
  const checksum = await abc.getChecksum({ session: s.id });
  assert.equal(typeof checksum.matches, "boolean");
  const sessions = await abc.listSessions();
  assert(sessions.some((item) => item.id === s.id));
  const search = await abc.search({ session: s.id, query: "lazy", kind: "method" });
  assert(Array.isArray(search.items));

  // 2. HAP session: entries, hap model, multi-entry scope, getMedia.
  const hapBytes = readFileSync(path.join(root, "sample.hap"));
  const hs = await abc.openSession(hapBytes, { name: "sample.hap" });
  assert.equal(hs.kind, "hap");
  const hapModel = await abc.getHap({ session: hs.id });
  assert(hapModel.config, "HAP config missing");
  const entries = await abc.listEntries({ session: hs.id });
  assert(entries.total >= 5, "expected HAP entries");
  const pngEntry = entries.items.find((e) => e.name.endsWith("icon.png"));
  assert(pngEntry, "icon.png entry not found");
  const media = await abc.getMedia({ session: hs.id, entry: pngEntry.index });
  assert.equal(media.mime, "image/png");
  // Parameter omitted / false => base64 variant regardless of media size.
  assert.equal(media.encoding, "base64");
  assert(media.base64.length > 20);
  const mediaFalse = await abc.getMedia({ session: hs.id, entry: pngEntry.index, blobUrl: false });
  assert.equal(mediaFalse.encoding, "base64");
  // Parameter blobUrl: true => Blob URL even for tiny images, skipping base64 round-trip.
  const blobMedia = await abc.getMedia({ session: hs.id, entry: pngEntry.index, blobUrl: true });
  assert.equal(blobMedia.encoding, "blob", "expected Blob URL when blobUrl:true");
  assert(blobMedia.url.startsWith("blob:"), "expected blob: URL, got " + blobMedia.url);
  const fetched = new Uint8Array(await (await fetch(blobMedia.url)).arrayBuffer());
  const expectedBase64Bytes = Buffer.from(media.base64, "base64");
  assert.equal(Buffer.compare(Buffer.from(fetched), expectedBase64Bytes), 0, "Blob URL bytes mismatch with base64 bytes");
  URL.revokeObjectURL(blobMedia.url);
  const abcEntry = entries.items.find((e) => e.name === "ets/modules.abc");
  assert(abcEntry, "ets/modules.abc entry missing");
  const abcInHap = await abc.getAbc({ session: hs.id, entry: abcEntry.index });
  assert(abcInHap.method_count > 0, "entry 0 ABC parse failed");
  // 300 KiB image: omitted parameter defaults to base64; blobUrl:true returns Blob URL.
  const bigEntry = entries.items.find((e) => e.name.endsWith("big.png"));
  assert(bigEntry, "big.png entry missing");
  const bigMedia = await abc.getMedia({ session: hs.id, entry: bigEntry.index });
  assert.equal(bigMedia.encoding, "base64", "omitted blobUrl parameter must default to base64");
  const bigBlob = await abc.getMedia({ session: hs.id, entry: bigEntry.index, blobUrl: true });
  assert.equal(bigBlob.encoding, "blob", "blobUrl:true must return Blob URL");
  assert(bigBlob.url.startsWith("blob:"));
  const bigBytes = new Uint8Array(await (await fetch(bigBlob.url)).arrayBuffer());
  assert.equal(bigBytes.byteLength, 8 + 300 * 1024);
  assert(bigBytes[8] === 65, "expected PNG marker payload byte A");
  URL.revokeObjectURL(bigBlob.url);
  await abc.closeSession(hs.id);

  // 3. Cancellation of active job terminates Worker and auto-restores sessions on retry.
  const controller = new AbortController();
  const pending = abc.search(
    { session: s.id, query: "e", kind: "string", case_sensitive: false },
    {
      signal: controller.signal,
      onProgress: (state) => {
        if (state === "running") controller.abort();
      },
    },
  );
  await assert.rejects(pending, (err) => {
    assert(err instanceof AbcdecoderError, label + ": expected AbcdecoderError instance, got " + err);
    assert.equal(err.code, "cancelled");
    return true;
  });
  // Same session ID must still work after Worker termination and transparent restore.
  const recovered = await abc.getModule({ session: s.id, record: "&lazy_probe&1" });
  assert.equal(recovered.source, detail.source, label + ": session did not restore identically after cancel");

  // 4. Pre-aborted and queued cancellation.
  const pre = new AbortController();
  pre.abort();
  await assert.rejects(
    abc.listModules({ session: s.id }, { signal: pre.signal }),
    (err) => err instanceof AbcdecoderError && err.code === "cancelled",
  );

  // 5. Invalid bytes error envelope propagation.
  await assert.rejects(
    abc.openSession(new Uint8Array(128), { name: "bad.bin" }),
    (err) => err instanceof AbcdecoderError && typeof err.code === "string" && err.code.length > 0,
  );

  // Signature verification via getHap in Node Worker WASM (now_unix auto-injected by SDK runtime).
  const signedBytes = readFileSync(path.join(root, "signed-node.hap"));
  const ss = await abc.openSession(signedBytes, { name: "signed-node.hap" });
  const sh = await abc.getHap({ session: ss.id });
  assert.equal(sh.verification.status, "verified", "signed HAP in Node WASM should verify: " + JSON.stringify(sh.verification.summary_text));
  assert.equal(sh.verification.package_integrity.status, "verified");
  assert.equal(sh.verification.hap_signature.status, "verified");
  assert.equal(sh.verification.profile.status, "verified");
  await abc.closeSession(ss.id);

  const tamperedBytes = readFileSync(path.join(root, "tampered-node.hap"));
  const ts2 = await abc.openSession(tamperedBytes, { name: "tampered-node.hap" });
  const th = await abc.getHap({ session: ts2.id });
  assert.equal(th.verification.status, "failed");
  assert.equal(th.verification.package_integrity.status, "failed");
  assert.equal(th.verification.hap_signature.status, "verified");
  await abc.closeSession(ts2.id);
  console.log("PASS Node Worker WASM HAP/Profile signature verification (valid + tampered)");

  await abc.closeSession(s.id);
  await abc.dispose();
  await assert.rejects(
    abc.listSessions(),
    (err) => err instanceof AbcdecoderError && err.code === "disposed",
  );
  console.log("PASS runtime suite (" + label + ")");
}
`;

writeFileSync(path.join(consumerDir, "suite.mjs"), sharedChecksSource);

// ESM run without calling process.exit (verifies idle worker unref).
writeFileSync(
  path.join(consumerDir, "esm.test.mjs"),
  `
import pkgJson from "abcdecoder/package.json" with { type: "json" };
import { createAbcdecoder, AbcdecoderError } from "abcdecoder";
import { runSuite } from "./suite.mjs";
if (pkgJson.name !== "abcdecoder" || pkgJson.version !== "0.11.0") throw new Error("unexpected package.json export");
await runSuite(createAbcdecoder, AbcdecoderError, "node-esm");
`,
);

// CJS run from .cjs file without calling process.exit.
writeFileSync(
  path.join(consumerDir, "cjs.test.cjs"),
  `
const assert = require("node:assert/strict");
const { createAbcdecoder, AbcdecoderError } = require("abcdecoder");
(async () => {
  const abc = await createAbcdecoder();
  const fs = require("node:fs");
  const path = require("node:path");
  const buf = fs.readFileSync(path.join(process.env.ABCDECODER_FIXTURES, "sendable.abc"));
  const s = await abc.openSession(buf, { name: "sendable.abc" });
  const info = await abc.getAbc({ session: s.id });
  assert(info.method_count > 0);
  const mods = await abc.listModules({ session: s.id });
  const detail = await abc.getModule({ session: s.id, record: "&shared&1" });
  assert(detail.source && detail.source.includes("sendable") || detail.source.includes("use sendable") || detail.source.length > 0);
  await abc.closeSession(s.id);
  console.log("PASS runtime suite (node-cjs)");
})().catch((err) => { console.error(err); process.exitCode = 1; });
`,
);

const env = { ...process.env, ABCDECODER_FIXTURES: fixturesDir };
execFileSync(process.execPath, ["esm.test.mjs"], { cwd: consumerDir, stdio: "inherit", env, timeout: 120_000 });
execFileSync(process.execPath, ["cjs.test.cjs"], { cwd: consumerDir, stdio: "inherit", env, timeout: 120_000 });

// 4. TypeScript consumer type resolution checks (.d.ts and .d.cts, node16 + bundler modes).
writeFileSync(
  path.join(consumerDir, "types-esm.ts"),
  `
import { createAbcdecoder, AbcdecoderError, type Abcdecoder, type ModuleDetail, type HapDetail, type CallOptions, type MediaResult } from "abcdecoder";

async function check(): Promise<void> {
  const abc: Abcdecoder = await createAbcdecoder();
  const options: CallOptions = { signal: undefined, onProgress: (state, progress) => { void state; void progress; } };
  const session = await abc.openSession(new Uint8Array(8), { name: "x.abc", ...options });
  const mod: ModuleDetail = await abc.getModule({ session: session.id, record: "&a&1" }, options);
  const hap: HapDetail = await abc.getHap({ session: session.id });
  const media: MediaResult = await abc.getMedia({ session: session.id, entry: 0, blobUrl: true });
  const err = new AbcdecoderError("x", "y");
  void mod; void hap; void media; void err.code;
  // @ts-expect-error platform methods are not on core Abcdecoder
  abc.platform;
  // @ts-expect-error unknown query name rejected
  abc.notAMethod({});
}
void check();
`,
);
writeFileSync(
  path.join(consumerDir, "tsconfig.json"),
  JSON.stringify(
    {
      compilerOptions: {
        target: "ES2022",
        module: "NodeNext",
        moduleResolution: "NodeNext",
        strict: true,
        noEmit: true,
        skipLibCheck: false,
      },
      include: ["types-esm.ts"],
    },
    null,
    2,
  ),
);
execFileSync(process.execPath, [tsBin, "-p", path.join(consumerDir, "tsconfig.json")], { stdio: "inherit" });

writeFileSync(
  path.join(consumerDir, "tsconfig-bundler.json"),
  JSON.stringify(
    {
      compilerOptions: {
        target: "ES2022",
        module: "ESNext",
        moduleResolution: "Bundler",
        strict: true,
        noEmit: true,
        skipLibCheck: false,
      },
      include: ["types-esm.ts"],
    },
    null,
    2,
  ),
);
execFileSync(process.execPath, [tsBin, "-p", path.join(consumerDir, "tsconfig-bundler.json")], { stdio: "inherit" });

// CJS require type resolution in NodeNext for a .cts consumer file.
writeFileSync(
  path.join(consumerDir, "types-cjs.cts"),
  `
import { createAbcdecoder, type Abcdecoder } from "abcdecoder";
async function check(): Promise<void> {
  const abc: Abcdecoder = await createAbcdecoder();
  const list = await abc.listSessions();
  void list;
}
void check();
`,
);
writeFileSync(
  path.join(consumerDir, "tsconfig-cjs.json"),
  JSON.stringify(
    {
      compilerOptions: {
        target: "ES2022",
        module: "NodeNext",
        moduleResolution: "NodeNext",
        strict: true,
        noEmit: true,
        skipLibCheck: false,
      },
      include: ["types-cjs.cts"],
    },
    null,
    2,
  ),
);
execFileSync(process.execPath, [tsBin, "-p", path.join(consumerDir, "tsconfig-cjs.json")], { stdio: "inherit" });

console.log("ALL PASS: npm pack + offline install + ESM/CJS runtime + cancellation restore + self-contained d.ts checks");
