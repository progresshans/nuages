import assert from "node:assert/strict";
import test from "node:test";
import { operations as board } from "./board.generated.js";
import { clientSchema } from "./fixture.js";
import { amountPattern, nonBlankPattern, paddedPattern, select } from "./openapi.js";
import { connectGenerated, InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";

const session = { ...board.session, access: "public" };
const key = board.articles_detail.id;
const org = "9007199254740993";
const product = "9223372036854775807";
const amount = { type: "string", pattern: amountPattern };
const text = { type: "string", minLength: 1, pattern: nonBlankPattern, not: { type: "string", pattern: "\\u0000" } };
const account = { user: null, csrf: "session-token" };
const order = { idempotency_key: "request-1", lines: [{ product_id: product, quantity: "2" }] };
const receipt = { id: product, total_minor: "9007199254740994" };

function object(properties, required = Object.keys(properties)) {
  return { type: "object", additionalProperties: false, properties, required };
}

function shop() {
  const orderReply = object({ id: key, total_minor: amount });
  const list = (collection, item) => ({
    method: "GET", path: "/v2/organizations/{org}/" + collection + "/", org: key, access: "session",
    query: { page: { type: "integer", minimum: 1 } },
    responses: { 200: object({ items: { type: "array", items: item } }) },
  });
  return clientSchema("shop", {
    session,
    login: { ...board.login, access: "session" },
    logout: { ...board.logout, access: "session" },
    products: list("products", object({ id: key, price_minor: amount })),
    orders: list("orders", orderReply),
    place: {
      method: "POST", path: "/v2/organizations/{org}/orders/", org: key, access: "session",
      query: {}, body: object({
        idempotency_key: text, lines: { type: "array", minItems: 1, items: object({ product_id: key, quantity: key }) },
      }),
      responses: { 200: orderReply, 201: orderReply },
    },
  });
}

function agenda() {
  const required = { ...text, "x-trim": true, maxLength: 10 };
  return clientSchema("agenda", {
    session,
    inquiry: {
      method: "POST", path: "/api/inquiries/", access: "guest", query: {},
      body: object({
        subject: required, message: required, contact: { type: ["string", "null"], "x-trim": true },
      }, ["subject", "message"]),
      responses: { 200: object({ received: { type: "boolean" } }) },
    },
  });
}

// Exercise the transport independently of code generation. The generator
// tests cover binding the individual method arguments to this call shape.
async function connect(client, doc, send, token = () => "current") {
  return connectGenerated(client, call => call, select(doc, client), (url, init) =>
    url === "/openapi.json" ? Response.json(doc) : send(url, init), token);
}

test("organization paths and receipt statuses preserve decimal strings exactly", async () => {
  const results = [
    Response.json({ items: [{ id: product, price_minor: "0" }] }),
    Response.json(receipt, { status: 201 }), Response.json(receipt), Response.json({ items: [receipt] }),
  ];
  const calls = [];
  const invoke = await connect("shop", shop(), (url, init) => {
    calls.push({ url, ...init });
    return results.shift();
  });
  const products = await invoke("products", { org, query: { page: 2 } });
  assert.deepEqual(products.items, [{ id: product, price_minor: "0" }]);
  for (const status of [201, 200]) {
    assert.deepEqual(await invoke("place", { org, body: order }), { status, body: receipt });
  }
  assert.deepEqual(await invoke("orders", { org }), { items: [receipt] });
  assert.equal(calls[0].url, "/v2/organizations/" + org + "/products/?page=2");
  for (const request of calls.slice(1, 3)) {
    assert.equal(request.url, "/v2/organizations/" + org + "/orders/");
    assert.equal(request.headers["X-CSRF-Token"], "current");
    assert.equal(request.credentials, "same-origin");
    assert.equal(request.redirect, "error");
    assert.deepEqual(JSON.parse(request.body), order);
  }
});

test("order row positions and API problem details survive without replaying a write", async () => {
  const field = { path: ["lines", "1", "quantity"], code: "invalid_quantity", params: { min: 1 } };
  const detail = { code: "validation_failed", status: 422, request_id: "request-8", errors: [field] };
  const replies = [
    Response.json(detail, { status: 422 }),
    Response.json({ code: "idempotency_conflict" }, { status: 409 }),
    Response.json({ ...receipt, total_minor: "-5" }, { status: 201 }),
  ];
  let calls = 0;
  const invoke = await connect("shop", shop(), () => { calls++; return replies.shift(); });
  for (const bad of ["", "../1", "01", "9223372036854775808", 1]) {
    await assert.rejects(invoke("place", { org: bad, body: order }), InvalidInput);
  }
  for (const quantity of ["0", "01", "1.5", "9223372036854775808", 1]) {
    const body = { ...order, lines: [...order.lines, { product_id: product, quantity }] };
    await assert.rejects(invoke("place", { org, body }), error => {
      assert.ok(error instanceof InvalidInput);
      assert.deepEqual(error.path, field.path);
      return true;
    });
  }
  for (const body of [{ ...order, lines: [] }, { ...order, lines: Array(1) }, { ...order, idempotency_key: " " }]) {
    await assert.rejects(invoke("place", { org, body }), InvalidInput);
  }
  assert.equal(calls, 0);
  await assert.rejects(invoke("place", { org, body: order }), error => {
    assert.ok(error instanceof Problem);
    assert.equal(error.request_id, detail.request_id);
    assert.equal(error.status, 422);
    assert.deepEqual(error.errors, [field]);
    return true;
  });
  await assert.rejects(invoke("place", { org, body: order }), error =>
    error instanceof Problem && error.status === 409 && error.code === "idempotency_conflict");
  await assert.rejects(invoke("place", { org, body: order }), OutcomeUnknown);
  assert.equal(calls, 3);
});

test("guest inquiries require session CSRF and follow Rust whitespace rules", async () => {
  let csrf;
  const writes = [];
  const invoke = await connect("agenda", agenda(), (url, init) => {
    if (init.method === "GET") return Response.json(account);
    assert.equal(url, "/api/inquiries/");
    assert.equal(init.headers["X-CSRF-Token"], account.csrf);
    assert.equal(init.mode, "same-origin");
    writes.push(JSON.parse(init.body));
    return Response.json({ received: true });
  }, () => csrf);
  const body = { subject: "Help", message: "Question", contact: null };
  await assert.rejects(invoke("inquiry", { body }), SessionChanged);
  csrf = "a\r\nInjected: value";
  await assert.rejects(invoke("inquiry", { body }), SessionChanged);
  csrf = (await invoke("session", {})).csrf;
  for (const subject of ["", " \u0085\t ", "a\0b", "x".repeat(11)]) {
    await assert.rejects(invoke("inquiry", { body: { ...body, subject } }), InvalidInput);
  }
  assert.deepEqual(await invoke("inquiry", { body }), { received: true });
  await invoke("inquiry", { body: { subject: "\uFEFF", message: "Question" } });
  assert.deepEqual(writes, [body, { subject: "\uFEFF", message: "Question" }]);
});

test("padded input checks the post-trim rule and keeps the original spelling on the wire", async () => {
  const doc = agenda();
  const fields = doc.paths["/api/inquiries/"].post.requestBody.content["application/json"].schema.properties;
  const canonical = { ...text, "x-trim": true, if: { pattern: paddedPattern }, else: { maxLength: 10 } };
  fields.subject = canonical;
  assert.deepEqual(select(doc, "agenda"), select(agenda(), "agenda"));
  fields.message = { ...canonical, maxLength: 8, else: { enum: ["Q", "OK"], maxLength: 2 } };
  const writes = [];
  const invoke = await connect("agenda", doc, (_, init) => {
    writes.push(JSON.parse(init.body));
    return Response.json({ received: true });
  });
  const body = { subject: " \u0085" + "🌻".repeat(10) + "\u3000", message: " OK " };
  await invoke("inquiry", { body });
  for (const [field, value] of [["subject", " " + "🌻".repeat(11) + " "], ["subject", "  "],
    ["message", " NO "], ["message", "       OK "], ["message", "Q\0"]]) {
    await assert.rejects(invoke("inquiry", { body: { ...body, [field]: value } }),
      error => error instanceof InvalidInput && error.path[0] === field);
  }
  assert.deepEqual(writes, [body]);
});

test("custom text checks the raw bound and leaves canonical validation to the server", async () => {
  const doc = agenda();
  const fields = doc.paths["/api/inquiries/"].post.requestBody.content["application/json"].schema.properties;
  fields.subject = {
    type: "string", not: text.not, "x-trim": true, "x-custom-normalization": true,
    "x-custom-validation": true, maxLength: 6,
    "x-normalized-schema": { minLength: 1, maxLength: 3, pattern: "^[A-Z]+$" },
  };
  const saved = select(doc, "agenda");
  const writes = [];
  const invoke = await connect("agenda", doc, (_, init) => {
    writes.push(JSON.parse(init.body));
    return Response.json({ received: true });
  });
  const body = { subject: " abc ", message: "Question" };
  await invoke("inquiry", { body });
  for (const subject of ["   a   ", "a\0b", 1, null]) {
    await assert.rejects(invoke("inquiry", { body: { ...body, subject } }), InvalidInput);
  }
  assert.deepEqual(writes, [body]);
  fields.subject["x-normalized-schema"].maxLength = 4;
  assert.notDeepEqual(select(doc, "agenda"), saved);
  fields.subject["x-normalized-schema"].unknown = "extra";
  assert.throws(() => select(doc, "agenda"), /subject.*x-normalized-schema.*unknown/);
  delete fields.subject["x-custom-normalization"];
  assert.throws(() => select(doc, "agenda"), /subject.*x-normalized-schema/);
});

test("conditional validation recognizes only the supported trim contract", () => {
  for (const change of [
    field => { field.if.pattern = ".*"; },
    field => { field.if.title = "different"; },
    field => { delete field["x-trim"]; },
    field => { delete field.if; },
    field => { delete field.else; },
    field => { field.else.maxLength = -1; },
    field => { field.else.enum = [0]; },
    field => { field.else.minItems = 1; },
    field => { field.else.pattern = ".*"; },
    field => { field.then = {}; },
  ]) {
    const doc = agenda();
    const fields = doc.paths["/api/inquiries/"].post.requestBody.content["application/json"].schema.properties;
    fields.subject = { ...text, "x-trim": true, if: { pattern: paddedPattern }, else: { maxLength: 10 } };
    change(fields.subject);
    assert.throws(() => select(doc, "agenda"), /subject/);
  }
});

test("contract drift identifies the operation and nested field without selecting server-only hooks", () => {
  const doc = shop();
  const place = doc.paths["/v2/organizations/{org}/orders/"].post;
  const hook = { operationId: "shop.delivery", "x-webhook": { rawBody: true }, security: [{ signature: [] }] };
  doc.paths["/hooks/delivery/"] = { post: hook };
  assert.deepEqual(Object.keys(select(doc, "shop")), ["session", "login", "logout", "products", "orders", "place"]);
  const fields = place.requestBody.content["application/json"].schema.properties;
  fields.lines.items.properties.quantity.multipleOf = 3;
  assert.throws(() => select(doc, "shop"), /shop\.place.*lines.*items.*quantity.*multipleOf/);
  for (const mutate of [
    op => delete op.responses[201],
    op => { op["x-webhook"] = { rawBody: true }; },
    op => { op.security = [{ signature: [] }]; },
    op => { op.parameters.find(p => p.name === "org").in = "query"; },
  ]) {
    const changed = shop();
    mutate(changed.paths["/v2/organizations/{org}/orders/"].post);
    assert.throws(() => select(changed, "shop"), /shop\.place/);
  }
  for (const mutate of [
    op => delete op["x-guest"],
    op => { op.security.push({}); },
    op => { op.parameters = op.parameters.filter(p => p.name !== "Origin"); },
    op => { op.parameters.push({ name: "Authorization", in: "header", required: true }); },
  ]) {
    const changed = agenda();
    mutate(changed.paths["/api/inquiries/"].post);
    assert.throws(() => select(changed, "agenda"), /inquiry/);
  }
});

test("nullable text can treat blanks as null without rewriting the posted value", async () => {
  const doc = agenda();
  const fields = doc.paths["/api/inquiries/"].post.requestBody.content["application/json"].schema.properties;
  const contact = {
    type: ["string", "null"], "x-trim": true, "x-empty-as-null": true,
    maxLength: 5, if: { pattern: paddedPattern }, else: { enum: ["Seoul"] },
  };
  fields.contact = contact;
  const methods = { ask: "inquiry" };
  const operations = select(doc, methods);
  const writes = [];
  const post = await connectGenerated(methods, call => call, operations, (url, opts) => {
    if (url === "/openapi.json") return Response.json(doc);
    writes.push(JSON.parse(opts.body));
    return Response.json({ received: true });
  }, () => "session");
  const body = { subject: "Trip", message: "When?", contact: "  " };
  await post("ask", { body });
  assert.deepEqual(writes, [body]);
  for (const value of [" ".repeat(6), "Rome"]) {
    await assert.rejects(post("ask", { body: { ...body, contact: value } }), InvalidInput);
  }
  fields.contact = { type: "string", "x-empty-as-null": true };
  assert.throws(() => select(doc, methods), /x-empty-as-null/);
});
