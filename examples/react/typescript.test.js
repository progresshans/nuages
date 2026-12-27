import assert from "node:assert/strict";
import fs from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { schema } from "./fixture.js";
import { generate, generatePair, update } from "./generate.js";

function directory(t) {
  const root = fs.mkdtempSync(join(tmpdir(), "nuages-client-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  return root;
}

function snapshot(root) {
  return fs.readdirSync(root).sort().map(name => [name, fs.readFileSync(join(root, name), "utf8")]);
}

test("reordering paths, parameters and fields leaves JS and declarations stable", () => {
  const doc = schema();
  const original = generatePair(doc);
  assert.equal(original.javascript, generate(doc));
  doc.paths = Object.fromEntries(Object.entries(doc.paths).reverse());
  for (const item of Object.values(doc.paths)) {
    for (const operation of Object.values(item)) {
      operation.parameters.reverse();
      const body = operation.requestBody?.content["application/json"].schema;
      if (body) body.properties = Object.fromEntries(Object.entries(body.properties).reverse());
    }
  }
  assert.deepEqual(generatePair(doc), original);
});

test("check both files without touching drift and reject bad schemas before publication", t => {
  const root = directory(t);
  const doc = schema();
  update(doc, "board", root);
  update(doc, "board", root, true);
  const declaration = join(root, "board.generated.d.ts");
  fs.appendFileSync(declaration, "// local change\n");
  const before = snapshot(root);
  assert.throws(() => update(doc, "board", root, true), /board\.generated\.d\.ts/);
  doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"]
    .schema.properties.title.unsupportedRule = true;
  assert.throws(() => update(doc, "board", root), /unsupportedRule/);
  assert.deepEqual(snapshot(root), before);
});

test("a failed second rename restores the complete previous JS and declaration pair", t => {
  const root = directory(t);
  const doc = schema();
  update(doc, "board", root);
  const before = snapshot(root);
  const original = fs.renameSync;
  t.mock.method(fs, "renameSync", (source, dest) => {
    if (dest === join(root, "board.generated.d.ts")) throw new Error("simulated filesystem failure");
    return original(source, dest);
  });
  doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"]
    .schema.properties.title.maxLength = 60;
  assert.throws(() => update(doc, "board", root), /simulated filesystem failure/);
  assert.deepEqual(snapshot(root), before);
});

test("nested type errors identify the operation and field before either client file changes", t => {
  const root = directory(t);
  const doc = schema();
  update(doc, "board", root);
  const before = snapshot(root);
  doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"]
    .schema.properties.title.enum = ["one", 2];
  assert.throws(() => update(doc, "board", root), /articles_update.*requestBody.*title.*enum/);
  assert.deepEqual(snapshot(root), before);
});

test("an enum member is a quoted value in both outputs", async () => {
  const doc = schema();
  const value = 'a";\nexport const bad = "b';
  doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"]
    .schema.properties.title.enum = [value];
  const { javascript, types } = generatePair(doc);
  const generated = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(javascript));
  assert.deepEqual(generated.operations.articles_update.body.properties.title.enum, [value]);
  assert.ok(types.includes(JSON.stringify(value)));
  assert.ok(!types.includes("\nexport const bad"));
});
