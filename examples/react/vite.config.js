import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

const target = new URL(process.env.NUAGES_BACKEND || "http://127.0.0.1:8000");
// This development proxy carries session cookies and credentials.
if (!["http:", "https:"].includes(target.protocol) ||
    !["127.0.0.1", "localhost", "[::1]"].includes(target.hostname) ||
    target.username || target.password || target.search || target.hash || target.pathname !== "/") {
  throw new Error("NUAGES_BACKEND must be a loopback HTTP(S) origin");
}
const backend = {
  target: target.origin,
  changeOrigin: false,
};

export default defineConfig({
  build: {
    rolldownOptions: {
      input: {
        board: fileURLToPath(new URL("./index.html", import.meta.url)),
        supply: fileURLToPath(new URL("./supply.html", import.meta.url)),
      },
    },
  },
  server: {
    host: "127.0.0.1",
    port: 5173,
    strictPort: true,
    // The server validates both the original browser Host and Origin.
    proxy: {
      "/openapi.json": backend,
      "/api/": backend,
    },
  },
});
