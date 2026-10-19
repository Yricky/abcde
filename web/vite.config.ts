import { defineConfig } from "vite";
import vue from "@vitejs/plugin-vue";

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      // Monaco 0.57 exports JS subpaths, but not the codicon stylesheet.
      "monaco-editor/codicon.css": new URL(
        "./node_modules/monaco-editor/esm/vs/base/browser/ui/codicons/codicon/codicon.css",
        import.meta.url,
      ).pathname,
    },
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    proxy: {
      "/api": {
        target: "http://127.0.0.1:16566",
        changeOrigin: true,
        configure(proxy) {
          proxy.on("proxyReq", (request) => {
            if (request.getHeader("origin"))
              request.setHeader("origin", "http://127.0.0.1:16566");
          });
        },
      },
    },
  },
  preview: { host: "127.0.0.1", port: 16566, strictPort: true },
  worker: { format: "es" },
});
