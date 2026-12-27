import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import { localServer } from "./local-server.js";

export default defineConfig({
  build: {
    rolldownOptions: {
      input: {
        board: fileURLToPath(new URL("./index.html", import.meta.url)),
        supply: fileURLToPath(new URL("./supply.html", import.meta.url)),
        shop: fileURLToPath(new URL("./shop.html", import.meta.url)),
      },
    },
  },
  server: localServer(),
  preview: localServer(),
});
