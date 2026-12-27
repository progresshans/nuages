import assert from "node:assert/strict";
import test from "node:test";
import { connect } from "./api.js";
import { board, operations } from "./board.generated.js";
import { schema } from "./fixture.js";
import { generate } from "./generate.js";

import { connectSupply } from "./supply-api.js";
import { operations as stock } from "./supply.generated.js";
import { connectGenerated, InvalidInput } from "./wire.js";

test("emit executable operation methods and constraints for a changed Board deployment", async () => {
  const document = schema();
  const patch = document.paths["/v1/posts/{id}/"].patch;
  patch.requestBody.content["application/json"].schema.properties.title.maxLength = 40;
  const source = generate(document);
  document.paths = Object.fromEntries(Object.entries(document.paths).reverse());
  patch.parameters.reverse();
  assert.equal(generate(document), source);
  const generated = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(source));
  const client = generated.board((name, inputs) => ({ operation: generated.operations[name], inputs }));
  const body = { title: "Edited", version: 5 };
  const { operation, inputs } = client.articles_update("17", body);
  assert.equal(operation.path, "/v1/posts/{id}/");
  assert.equal(operation.method, "PATCH");
  assert.equal(operation.body.properties.title.maxLength, 40);
  assert.deepEqual(inputs, { id: "17", body, query: {} });
  assert.deepEqual(client.articles_list({ page: 2 }).inputs.query, { page: 2 });
  await assert.rejects(connect(() => Response.json(document)), /Regenerate/);
});

test("unsafe or unsupported operation contracts fail before dispatch", async () => {
  for (const alter of [
    doc => { delete doc.paths["/v1/login/"]; },
    doc => { doc.paths["/v1/second/"] = doc.paths["/v1/login/"]; },
    doc => { doc.components.securitySchemes.session.in = "query"; },
    doc => { doc.paths["/v1/login/"].post.security = [{}]; },
    doc => { doc.paths["/v1/login/"].post.parameters.pop(); },
    doc => { doc.paths["/v1/login/"].post.parameters[1].required = false; },
    doc => { doc.paths["/v1/posts/{id}/"].patch.parameters[1].schema.pattern = ".*"; },
    doc => { doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"].schema.required = []; },
    doc => { doc.paths["/v1/login/"].post.requestBody.content["application/json"].schema.not = {}; },
    ...["//other.test/login/", "/bad/../login/", "/bad/%2e%2e/login/", "/bad\\login/", "/login/?next=a"]
      .map(path => doc => { doc.paths[path] = doc.paths["/v1/login/"]; delete doc.paths["/v1/login/"]; }),
  ]) {
    const document = schema();
    alter(document);
    assert.throws(() => generate(document));
    const calls = [];
    await assert.rejects(connect(url => { calls.push(url); return Response.json(document); }));
    assert.deepEqual(calls, ["/openapi.json"]);
  }
});

function catalogDocument() {
  const doc = schema();
  doc.paths = {};
  for (const [name, version] of [["names", "v1"], ["catalog", "v2"]]) {
    const operation = stock[name];
    const headers = {
      "API-Version": { required: true, schema: { type: "string", const: version } },
    };
    doc.paths[operation.path] = { get: {
      operationId: "supply.catalog_" + version,
      "x-api-version": version,
      security: [{}, { session: [] }],
      parameters: Object.entries(operation.query).map(([name, schema]) =>
        ({ name, in: "query", required: false, schema: structuredClone(schema) })),
      responses: {
        200: { headers, content: { "application/json": { schema: structuredClone(operation.responses[200]) } } },
        400: { headers: structuredClone(headers),
          content: { "application/problem+json": { schema: { $ref: "#/components/schemas/Problem" } } } },
      },
    } };
  }
  return doc;
}

test("bounded decimal keys and NUL-free writes keep null and omission distinct", async () => {
  const document = schema();
  const writes = [];
  const client = await connectGenerated("board", board, operations, (url, options) => {
    if (url === "/openapi.json") return Response.json(document);
    writes.push([url, JSON.parse(options.body)]);
    return new Response(null, { status: 204 });
  }, () => "token");
  const id = "9223372036854775807";
  const body = { title: "한 😀", version: 1 };
  await client.articles_update(id, body);
  await client.articles_update("999999999999999999", { review_note: null, version: 2 });
  for (const bad of ["9223372036854775808", "9999999999999999999", "10000000000000000000", "01"]) {
    await assert.rejects(client.articles_update(bad, body), InvalidInput);
  }
  for (const field of ["title", "content", "review_note"]) {
    await assert.rejects(client.articles_update(id, { ...body, [field]: "x\0y" }), InvalidInput);
  }
  assert.deepEqual(writes, [
    ["/v1/posts/" + id + "/", body],
    ["/v1/posts/999999999999999999/", { review_note: null, version: 2 }],
  ]);
});

test("only exact supported string exclusions are accepted", async () => {
  for (const change of [
    (id, title) => { title.not.pattern = "^anything"; },
    (id, title) => { title.not.minLength = 1; },
    (id, title) => { title.type = "integer"; },
    (id, title) => { title.anyOf = [{ type: "string" }]; },
    id => { id.not.minLength = 18; },
    id => { id.not.pattern += "$"; },
    id => { id.not.unexpected = 1; },
    id => { id.maxLength = 20; },
    id => { delete id.pattern; },
  ]) {
    const document = schema();
    const patch = document.paths["/v1/posts/{id}/"].patch;
    const id = patch.parameters.find(p => p.name === "id").schema;
    change(id, patch.requestBody.content["application/json"].schema.properties.title);
    assert.throws(() => generate(document), /Unsupported/);
    await assert.rejects(connect(() => Response.json(document)), /Unsupported/);
  }
});

test("legacy schemas without exclusions still round-trip with their original rules", async () => {
  const document = schema();
  const patch = document.paths["/v1/posts/{id}/"].patch;
  delete patch.parameters.find(p => p.name === "id").schema.not;
  delete patch.requestBody.content["application/json"].schema.properties.title.not;
  const client = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(generate(document)));
  const send = url => url === "/openapi.json" ? Response.json(document) : new Response(null, { status: 204 });
  const api = await connectGenerated("board", client.board, client.operations, send, () => "token");
  await api.articles_update("42", { title: "a\0b", version: 1 });
  await assert.rejects(connect(send), /Regenerate/);
});

test("generated Supply calls enforce separate query, header and visibility contracts", async () => {
  const doc = catalogDocument();
  const code = generate(doc, "supply");
  assert.throws(() => generate(doc, "../../path"));
  const emitted = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(code));
  assert.deepEqual(emitted.operations, stock);
  const v1 = { page: 1, has_next: false, items: [{ name: "Old catalog" }] };
  const v2 = { page: 2, has_next: false, items: [{ id: "9007199254740993", sku: "A" }, {}] };
  const calls = [];
  const api = await connectSupply(url => {
    calls.push(url);
    if (url === "/openapi.json") return Response.json(doc);
    const legacy = url.startsWith("/api/v1/");
    return Response.json(legacy ? v1 : v2, { headers: { "API-Version": legacy ? "v1" : "v2" } });
  });
  await assert.rejects(api.names({ q: "unsupported" }), InvalidInput);
  await assert.rejects(api.catalog({ page: 0 }), InvalidInput);
  assert.deepEqual(await api.names({ page: 1 }), v1);
  assert.deepEqual(await api.catalog({ page: 2, q: "A & B" }), v2);
  assert.deepEqual(calls, ["/openapi.json", "/api/v1/catalog/?page=1", "/api/v2/catalog/?page=2&q=A+%26+B"]);
  for (const [data, version, fails] of [
    [v2, "v1", /Unexpected API-Version/],
    [v2, null, /Unexpected API-Version/],
    [{ ...v2, items: [{ on_hand: "100" }] }, "v2", /response shape/],
    [{ ...v2, items: [{ id: "9223372036854775808" }] }, "v2", /response shape/],
  ]) {
    const client = await connectSupply(url => url === "/openapi.json" ? Response.json(doc) :
      Response.json(data, { headers: version ? { "API-Version": version } : {} }));
    await assert.rejects(client.catalog(), fails);
  }
});

test("reject version or shape drift before any catalog call, allow added languages", async () => {
  for (const alter of [
    op => { op["x-api-version"] = "stale"; },
    op => { delete op.responses[400].headers; },
    op => { op.responses[200].headers["API-Version"].schema.const = "v3"; },
    op => { op.security = [{ session: [] }]; },
    op => { op.parameters.find(p => p.name === "lang").schema.enum = ["en"]; },
    op => { delete op.responses[200].content["application/json"].schema.properties.items.items.properties.sku; },
  ]) {
    const doc = catalogDocument();
    alter(doc.paths["/api/v2/catalog/"].get);
    const calls = [];
    await assert.rejects(connectSupply(url => { calls.push(url); return Response.json(doc); }));
    assert.deepEqual(calls, ["/openapi.json"]);
  }
  const localized = catalogDocument();
  localized.paths["/api/v1/catalog/"].get.parameters.find(p => p.name === "lang").schema.enum.push("fr");
  const client = await connectSupply(url => {
    if (url === "/openapi.json") return Response.json(localized);
    assert.equal(url, "/api/v1/catalog/?lang=fr");
    return Response.json({ page: 1, has_next: false, items: [] }, { headers: { "API-Version": "v1" } });
  });
  await client.names({ lang: "fr" });
});

test("deprecation metadata must match the dates and headers of each response", async () => {
  const doc = catalogDocument();
  const op = doc.paths["/api/v1/catalog/"].get;
  op.deprecated = true;
  op["x-deprecated-since"] = "2026-01-01";
  op["x-sunset"] = "2027-01-01";
  assert.throws(() => generate(doc, "supply"));
  const start = "@" + Date.parse("2026-01-01") / 1000;
  const end = new Date("2027-01-01").toUTCString();
  for (const response of Object.values(op.responses)) {
    response.headers.Deprecation = { required: true, schema: { type: "string", const: start } };
    response.headers.Sunset = { required: true, schema: { type: "string", const: end } };
  }
  const source = generate(doc, "supply");
  const emitted = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(source));
  assert.deepEqual(emitted.operations.names.headers, {
    "API-Version": "v1", Deprecation: start, Sunset: end,
  });
  assert.deepEqual(emitted.operations.catalog.headers, { "API-Version": "v2" });
  await assert.rejects(connectSupply(() => Response.json(doc)), /Regenerate the Supply client/);
  for (const date of ["2025-12-31", "2027-02-29", "not-a-date"]) {
    op["x-sunset"] = date;
    assert.throws(() => generate(doc, "supply"));
  }
});
