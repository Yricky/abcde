import { defineConfig } from "vite";
import type { Plugin } from "vite";
import vue from "@vitejs/plugin-vue";
import { execFileSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const sdkBuildScript = path.resolve(
  here,
  "../packages/abcdecoder/scripts/build.mjs",
);

/**
 * Vite manages building the linked `abcdecoder` SDK (TS bundle + WASM binary)
 * once per Vite process in `buildStart`, so `vite` and `vite build` work out of
 * the box even on a clean checkout without packages/abcdecoder/dist.
 */
function ensureAbcdecoderBuilt(): Plugin {
  let done = false;
  return {
    name: "ensure-abcdecoder-built",
    buildStart() {
      if (done) return;
      done = true;
      execFileSync(process.execPath, [sdkBuildScript], {
        stdio: "inherit",
        cwd: here,
      });
    },
  };
}

export default defineConfig({
  base: "./",
  plugins: [ensureAbcdecoderBuilt(), vue()],
  resolve: {
    alias: {
      // Monaco 0.57 exports JS subpaths, but not the codicon stylesheet.
      "monaco-editor/codicon.css": new URL(
        "./node_modules/monaco-editor/esm/vs/base/browser/ui/codicons/codicon/codicon.css",
        import.meta.url,
      ).pathname,
    },
  },
  optimizeDeps: {
    // Keep the local linked SDK unbundled by prepack so Vite can resolve its
    // `new Worker(new URL(...))` and `.wasm` asset references.
    exclude: ["abcdecoder"],
  },
  build: {
    outDir: "dist",
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    fs: {
      // Allow serving the linked local SDK (`link:../packages/abcdecoder`) in dev.
      allow: [".", "../packages"],
    },
  },
  preview: {
    host: "127.0.0.1",
    port: 4173,
    strictPort: true,
    outDir: "dist",
  },
  worker: { format: "es" },
});
