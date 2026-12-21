import { defineConfig } from "vite";

const backend = {
  target: process.env.NUAGES_BACKEND || "http://127.0.0.1:8000",
  changeOrigin: false,
};

export default defineConfig({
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
