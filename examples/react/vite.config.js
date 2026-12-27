import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { localServer } from "./local-server.js";

// The optional static output travels independently of the Rust checkout.
// Vite's dependency report does not cover its virtual preload module.
const notices = {
  name: "nuages:static-notices",
  apply: "build",
  generateBundle() {
    for (const fileName of ["LICENSE-MIT", "LICENSE-APACHE"]) {
      const source = readFileSync(new URL(`../../${fileName}`, import.meta.url));
      this.emitFile({ type: "asset", fileName, source });
    }
    const vite = new URL("LICENSE.md", import.meta.resolve("vite/package.json"));
    const [source] = readFileSync(vite, "utf8").split("\n# Licenses of bundled dependencies");
    this.emitFile({ type: "asset", fileName: "VITE-LICENSE.md", source });
  },
};

export default defineConfig({
  plugins: [react(), notices],
  build: {
    license: { fileName: "THIRD-PARTY-NOTICES.md" },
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
