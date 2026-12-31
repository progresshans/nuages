import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { operations as board } from "./board.generated.js";
import { clientSchema, schema } from "./fixture.js";
import { generatePair } from "./generate.js";
import { connectGenerated, InvalidInput } from "./wire.js";

const key = board.articles_detail.id;
const scan = { scan: "supply.stock_check" };
const books = { authors: "library.authors" };
const scanner = "/api/stock-check/";
const authors = "/api/books/{id}/authors/";
const text = { type: "string" };
const huge = "9223372036854775807";
const repeated = items => ({ type: "array", minItems: 1, items });
const object = properties => ({
  type: "object", properties, required: Object.keys(properties), additionalProperties: false,
});

// Mirror Supply's ScanResult and Books' Page<CreditCard>. The candidate
// run reuses the exact Supply document generated for the catalog profile.
function supply() {
  const product = {
    ...object({ id: { type: "string", pattern: "^[1-9][0-9]*$" }, sku: text,
      on_hand: { type: "string", pattern: "^[0-9]+$" } }),
    type: ["object", "null"],
  };
  return clientSchema(scan, { scan: {
    method: "GET", path: scanner, access: "session", query: { id: repeated(key) },
    requiredQuery: ["id"], responses: { 200: object({ items: { type: "array", items: product } }) },
  } });
}

function library() {
  return clientSchema(books, { authors: {
    method: "GET", path: authors, id: key, access: "session",
    query: { page: { type: "integer", minimum: 1, maximum: 4294967295 } },
    responses: { 200: object({
      page: { type: "integer", minimum: 1 }, has_next: { type: "boolean" },
      items: { type: "array", items: object({ id: key, author_id: key, name: text }) },
    }) },
  } });
}

async function emit(document, routes) {
  const pair = generatePair(document, routes);
  const module = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(pair.javascript));
  return { ...module, types: pair.types };
}

async function scannerClient(document) {
  const { nuages, operations, types } = await emit(document, scan);
  assert.match(types, /"scan"\(query: Query<"scan">\)/);
  assert.match(types, /"id": NonEmpty<string>;/);
  assert.deepEqual(operations.scan.requiredQuery, ["id"]);
  assert.ok(!Object.hasOwn(operations.scan, "id"));
  const paths = [];
  const item = { id: huge, sku: "N-10", on_hand: "0" };
  const client = await connectGenerated(scan, nuages, operations, path => {
    if (path === "/openapi.json") return Response.json(document);
    paths.push(path);
    return Response.json({ items: paths.length === 1 ? [item, null, item] : [{ ...item, on_hand: "-1" }] });
  });
  for (const bad of [undefined, {}, { id: [] }, { id: "1" }, { id: [1] }, { id: ["01"] },
      { id: ["0"] }, { id: ["9223372036854775808"] }, { id: Array(1) }]) {
    await assert.rejects(client.scan(bad), InvalidInput);
  }
  await assert.rejects(client.scan({ id: ["2", "abc"] }),
    error => error instanceof InvalidInput && error.path.join(".") === "id.1");
  assert.deepEqual(paths, []);
  assert.deepEqual(await client.scan({ id: [huge, "7", huge] }), { items: [item, null, item] });
  assert.deepEqual(paths, [scanner + "?id=" + huge + "&id=7&id=" + huge]);
  await assert.rejects(client.scan({ id: ["7"] }), /response shape/);
}

test("repeated scanner keys preserve order, duplicates and missing positions", () => scannerClient(supply()));
if (process.env.NUAGES_SUPPLY_SCHEMA) {
  test("generate the scanner from the same Supply describe as the catalog", () =>
    scannerClient(JSON.parse(readFileSync(process.env.NUAGES_SUPPLY_SCHEMA, "utf8"))));
}

test("a book id can precede a child collection without becoming a query argument", async () => {
  const document = library();
  const { nuages, operations, types } = await emit(document, books);
  assert.match(types, /"authors"\(id: Path<"authors">\["id"\], query\?: Query<"authors">\)/);
  const paths = [];
  const page = { page: 2, has_next: false, items: [{ id: "5", author_id: "1", name: "Kim" }] };
  const client = await connectGenerated(books, nuages, operations, url => {
    if (url === "/openapi.json") return Response.json(document);
    paths.push(url);
    return Response.json(page);
  });
  await assert.rejects(client.authors("0"), InvalidInput);
  await assert.rejects(client.authors("4", { id: ["1"] }), InvalidInput);
  assert.deepEqual(await client.authors(huge, { page: 2 }), page);
  assert.deepEqual(paths, ["/api/books/" + huge + "/authors/?page=2"]);
});

test("path id and required query id have separate validation and serialization", async () => {
  const document = library();
  const parameters = document.paths[authors].get.parameters;
  parameters.push(
    { name: "id", in: "query", required: true, schema: key },
    { name: "tag", in: "query", required: false, style: "form", explode: true, schema: repeated(text) },
    { name: "ticket", in: "query", required: false, schema: {
      type: "string", format: "uuid", minLength: 36, maxLength: 36,
      pattern: "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
    } },
  );
  const pair = generatePair(document, books);
  parameters.reverse();
  assert.deepEqual(generatePair(document, books), pair);
  const { nuages, operations, types } = await emit(document, books);
  assert.match(types, /"authors"\(id: Path<"authors">\["id"\], query: Query<"authors">\)/);
  assert.match(types, /"tag"\?: NonEmpty<string>;/);
  const paths = [];
  const api = await connectGenerated(books, nuages, operations, path => {
    if (path === "/openapi.json") return Response.json(document);
    paths.push(path);
    return Response.json({ items: [], page: 1, has_next: false });
  });
  const ticket = "ed05a5ef-746c-44d8-a02c-2b312a1a214b";
  await assert.rejects(api.authors("8"), InvalidInput);
  await assert.rejects(api.authors("8", { id: "2", tag: [] }), InvalidInput);
  await assert.rejects(api.authors("8", { id: "2", ticket: ticket.toUpperCase() }), InvalidInput);
  await api.authors("8", { id: "2", tag: ["a+b", "a & b"], ticket });
  assert.deepEqual(paths, ["/api/books/8/authors/?id=2&tag=a%2Bb&tag=a+%26+b&ticket=" + ticket]);
});

test("unsupported path placeholders and query encodings fail before making a call", async () => {
  for (const path of ["/books/{id}/authors/{credit}/", "/books/{id}/{id}/", "/books/X{id}/",
      "//other.example/{id}/authors/", "/books/../{id}/", "/books/{id}/%2F/"]) {
    const doc = library();
    doc.paths = { [path]: doc.paths[authors] };
    assert.throws(() => generatePair(doc, books), /path/);
  }
  for (const edit of [
    (param, params) => params.push(param),
    (param, params) => params.push({ ...param, in: "path" }),
    param => { delete param.explode; },
    param => { param.explode = false; },
    param => { param.style = "pipeDelimited"; },
    param => { param.allowReserved = true; },
    param => { param.schema.minItems = 0; },
    param => { param.schema.maxItems = 0; },
    param => { param.schema.items = repeated(text); },
    param => { param.schema.items = object({ name: text }); },
  ]) {
    const doc = supply();
    const params = doc.paths[scanner].get.parameters;
    edit(params.find(p => p.name === "id"), params);
    assert.throws(() => generatePair(doc, scan), /parameters/);
  }
  const { nuages, operations } = await emit(supply(), scan);
  for (const edit of [
    param => { param.required = false; },
    param => { param.schema = text; delete param.style; delete param.explode; },
  ]) {
    const live = supply();
    edit(live.paths[scanner].get.parameters.find(p => p.name === "id"));
    const calls = [];
    await assert.rejects(connectGenerated(scan, nuages, operations, path => {
      calls.push(path);
      return Response.json(live);
    }), /Regenerate/);
    assert.deepEqual(calls, ["/openapi.json"]);
  }
});

test("nullable choices distinguish an explicit empty spelling, null and omission", async () => {
  const routes = { save: "tiers.save" };
  const doc = clientSchema(routes, { save: {
    method: "POST", path: "/tiers/", query: {}, access: "session", responses: { 204: null },
    body: { type: "object", additionalProperties: false, properties: {
      tier: { type: ["string", "null"], enum: ["pro", null, ""], "x-empty-as-null": true },
    } },
  } });
  const { nuages, operations, types } = await emit(doc, routes);
  assert.match(types, /"tier"\?: "pro" \| null \| "";/);
  const sent = [];
  const api = await connectGenerated(routes, nuages, operations, (path, init) => {
    if (path === "/openapi.json") return Response.json(doc);
    sent.push(JSON.parse(init.body));
    return new Response(null, { status: 204 });
  }, () => "token");
  for (const input of [{}, { tier: "" }, { tier: null }]) await api.save(input);
  await assert.rejects(api.save({ tier: "unknown" }), InvalidInput);
  assert.deepEqual(sent, [{}, { tier: "" }, { tier: null }]);
});

test("named profiles keep their original final path id and optional scalar query constraints", () => {
  const doc = schema();
  const path = "/v1/posts/{id}/";
  doc.paths[path + "authors/"] = doc.paths[path];
  delete doc.paths[path];
  assert.throws(() => generatePair(doc), /path.id/);
  for (const param of [
    { name: "key", in: "query", schema: text, required: true },
    { name: "key", in: "query", schema: repeated(key), style: "form", explode: true, required: false },
  ]) {
    const changed = schema();
    changed.paths["/v1/posts/"].get.parameters.push(param);
    assert.throws(() => generatePair(changed), /parameters.key/);
  }
});
