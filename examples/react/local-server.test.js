import test from "node:test";
import assert from "node:assert/strict";
import { localServer } from "./local-server.js";

test("serve development and preview on a fixed local origin", () => {
  const { host, port, strictPort, proxy } = localServer({
    NUAGES_BACKEND: "http://127.0.0.1:18788", NUAGES_FRONTEND_PORT: "15173",
  });
  assert.deepEqual([host, port, strictPort], ["127.0.0.1", 15173, true]);
  const forwarded = path => Object.entries(proxy)
    .find(([key]) => key.startsWith("^") ? new RegExp(key).test(path) : path.startsWith(key))?.[1];
  for (const url of ["/openapi.json", "/openapi.json?lang=en", "/api/session/"]) {
    assert.deepEqual(forwarded(url), { target: "http://127.0.0.1:18788", changeOrigin: false });
  }
  for (const url of ["/", "/openapi.json.bak", "/api-notes/", "/hooks/carrier/"]) {
    assert.equal(forwarded(url), undefined);
  }
  assert.equal(localServer({}).port, 5173);
});

test("reject ambiguous proxy origins and listening ports", () => {
  for (const origin of ["https://example.test/", "http://localhost/api", "http://127.0.0.1:5173"]) {
    assert.throws(() => localServer({ NUAGES_BACKEND: origin }));
  }
  for (const port of ["", "0", "5173x", "65536", " 8080"]) {
    assert.throws(() => localServer({ NUAGES_FRONTEND_PORT: port }));
  }
});
