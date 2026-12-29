import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, rmSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "tsup";

const pkgDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(pkgDir, "../..");
const targetTriple = "wasm32-unknown-unknown";
process.chdir(pkgDir);

execFileSync(
  "cargo",
  [
    "build",
    "--release",
    "--locked",
    "--manifest-path",
    path.join(repoRoot, "rust/Cargo.toml"),
    "-p",
    "abcde-wasm",
    "--target",
    targetTriple,
  ],
  { stdio: "inherit", cwd: repoRoot },
);

const cargoTarget = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.join(repoRoot, "rust/target");
const builtWasm = path.join(
  cargoTarget,
  targetTriple,
  "release",
  "abcde_wasm.wasm",
);

const distDir = path.join(pkgDir, "dist");
const srcDir = path.join(pkgDir, "src");
const tsconfig = path.join(pkgDir, "tsconfig.json");
rmSync(distDir, { recursive: true, force: true });
mkdirSync(distDir, { recursive: true });

const common = {
  cwd: pkgDir,
  tsconfig,
  target: "es2022",
  splitting: false,
  sourcemap: false,
  clean: false,
  outDir: distDir,
};

await build({
  ...common,
  entry: { index: path.join(srcDir, "index.ts") },
  format: ["esm"],
  platform: "node",
  dts: true,
});

await build({
  ...common,
  entry: { browser: path.join(srcDir, "browser.ts") },
  format: ["esm"],
  platform: "browser",
  dts: true,
});

await build({
  ...common,
  entry: { "browser-worker": path.join(srcDir, "browser-worker.ts") },
  format: ["esm"],
  platform: "browser",
  dts: false,
});

await build({
  ...common,
  entry: { worker: path.join(srcDir, "node-worker.ts") },
  format: ["cjs"],
  platform: "node",
  dts: false,
  outExtension: () => ({ js: ".cjs" }),
});

await build({
  ...common,
  entry: { index: path.join(srcDir, "cjs.ts") },
  format: ["cjs"],
  platform: "node",
  dts: true,
  outExtension: () => ({ js: ".cjs" }),
});

copyFileSync(builtWasm, path.join(distDir, "abcdecoder.wasm"));

const expected = [
  "index.js",
  "index.cjs",
  "index.d.ts",
  "index.d.cts",
  "browser.js",
  "browser.d.ts",
  "browser-worker.js",
  "worker.cjs",
  "abcdecoder.wasm",
];
for (const file of expected) {
  const full = path.join(distDir, file);
  if (!existsSync(full)) {
    throw new Error(
      `Build output missing expected file: ${file}; dist contains: ${readdirSync(distDir).join(", ")}`,
    );
  }
}
console.log("Built abcdecoder package dist:");
for (const file of expected) {
  console.log(`  ${file}: ${(statSync(path.join(distDir, file)).size / 1024).toFixed(1)} KiB`);
}
