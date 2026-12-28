import assert from "node:assert/strict";
import test from "node:test";
import { clientSchema } from "./fixture.js";
import { generatePair } from "./generate.js";
import { operations, orderRequests } from "./orderRequests.generated.js";
import { operations as normal } from "./shop.generated.js";
import { connectOrderRequests } from "./shop-api.js";
import { connectGenerated, InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";

const org = "9007199254740997";
const id = "9007199254740999";
const intent = { org, owner: "7", body: {
  idempotency_key: "order-7",
  lines: [{ product_id: "5", quantity: "2" }],
} };
const session = { user: { id: intent.owner, username: "buyer" }, csrf: "owner-session" };
const submission = { id, status_url: `/api/organizations/${org}/order-requests/${id}/` };
const tag = 'W/"pending"';
const progress = (approved = false, current = tag) =>
  Response.json({ id, approved }, { headers: { ETag: current } });
const unchanged = (current = tag) => new Response(null, { status: 304, headers: { ETag: current } });

function schema() {
  return clientSchema("orderRequests", operations);
}

async function desk(send) {
  const initial = [Response.json(schema()), Response.json(session)];
  const client = await connectOrderRequests((url, init) => initial.shift() ?? send(url, init));
  assert.deepEqual(await client.session(), session.user);
  return client;
}

test("only the tracking profile accepts the new submission and conditional response contracts", async () => {
  assert.throws(() => generatePair(clientSchema("shop", normal), "orderRequests"), /Missing operation: submit/);
  const document = schema();
  const pair = generatePair(document, "orderRequests");
  const generated = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(pair.javascript));
  assert.deepEqual(generated.operations, operations);
  assert.ok(!Object.hasOwn(normal, "progress") && !Object.hasOwn(operations, "place"));
  for (const change of [
    (submit, _) => { delete submit.responses[202]; },
    (submit, _) => { submit.responses[201] = submit.responses[202]; },
    (_, read) => { delete read.responses[304]; },
    (_, read) => { read.responses[304].content = read.responses[200].content; },
    (_, read) => { delete read.responses[200].headers.ETag; },
    (_, read) => { read.responses[304].headers.ETag.required = false; },
    (_, read) => { read.parameters.find(p => p.name === "If-None-Match").required = true; },
    (_, read) => { read.parameters.find(p => p.name === "If-None-Match").in = "query"; },
    (_, read) => { read.security.push({}); },
  ]) {
    const doc = schema();
    change(doc.paths[operations.submit.path].post, doc.paths[operations.progress.path].get);
    assert.throws(() => generatePair(doc, "orderRequests"), /Unsupported/);
    await assert.rejects(connectOrderRequests(() => Response.json(doc)), /Unsupported/);
  }
});

test("generated progress client validates a single ETag and returns no body on a matching 304", async () => {
  const replies = [progress(), unchanged(), unchanged('"other"'), unchanged(), Response.json({ id, approved: true })];
  const requests = [];
  const client = await connectGenerated("orderRequests", orderRequests, operations, (path, init) => {
    if (path === "/openapi.json") return Response.json(schema());
    requests.push({ path, ...init });
    return replies.shift();
  });
  const first = await client.progress(org, id, { lang: "ko" });
  assert.deepEqual(first, { status: 200, headers: { ETag: tag }, body: { id, approved: false } });
  const headers = { "If-None-Match": first.headers.ETag };
  const second = await client.progress(org, id, { lang: "ko" }, headers);
  assert.deepEqual(second, { status: 304, headers: { ETag: tag }, body: undefined });
  assert.equal(requests[0].path, submission.status_url + "?lang=ko");
  assert.equal(requests[0].headers["If-None-Match"], undefined);
  assert.equal(requests[1].headers["If-None-Match"], tag);
  assert.equal(requests[1].cache, "no-store");
  for (const value of ["*", '"a", "b"', '"a"\r\n', "unquoted", null, 2]) {
    await assert.rejects(client.progress(org, id, {}, { "If-None-Match": value }), InvalidInput);
  }
  await assert.rejects(client.progress(org, id, headers), InvalidInput);
  await assert.rejects(client.progress(org, id, {}, { "X-Other": "test" }), InvalidInput);
  assert.equal(requests.length, 2);
  await assert.rejects(client.progress(org, id, {}, headers), /Unexpected 304/);
  await assert.rejects(client.progress(org, id), /Unexpected 304/);
  await assert.rejects(client.progress(org, id), /ETag/);
});

test("a submission may be replayed and only a successful revalidation reuses approval state", async () => {
  const requests = [];
  const replies = [
    Response.json(submission, { status: 202 }), Response.json(submission), progress(), unchanged(),
    progress(true, '"approved"'), Response.json({ code: "not_found" }, { status: 404 }),
    progress(), progress(), progress(),
  ];
  const api = await desk((path, init) => {
    requests.push({ path, ...init });
    return replies.shift();
  });
  assert.equal((await api.place(intent)).status, 202);
  assert.equal((await api.place(intent)).status, 200);
  assert.deepEqual(JSON.parse(requests[0].body), intent.body);
  assert.equal(requests[0].body, requests[1].body);
  assert.equal(requests[0].headers["X-CSRF-Token"], session.csrf);
  assert.deepEqual(await api.progress(org, id), { status: 200, approved: false });
  assert.deepEqual(await api.progress(org, id), { status: 304, approved: false });
  assert.deepEqual(await api.progress(org, id), { status: 200, approved: true });
  await assert.rejects(api.progress(org, id), error => error instanceof Problem && error.status === 404);
  await api.progress(org, id);
  await api.progress(org, id, "en");
  await api.progress("9", id, "en");
  assert.deepEqual(requests.slice(2).map(req => req.headers["If-None-Match"]),
    [undefined, tag, tag, '"approved"', undefined, undefined, undefined]);
});

test("a changed actor discards in-flight progress and cannot inherit an earlier validator", async () => {
  const waiting = Promise.withResolvers();
  const next = { ...session, user: { id: "8", username: "peer" } };
  const replies = [progress(), waiting.promise, Response.json(next), Response.json(next), progress()];
  const tags = [];
  const api = await desk((path, init) => {
    if (path === submission.status_url) tags.push(init.headers["If-None-Match"]);
    return replies.shift();
  });
  await api.progress(org, id);
  const stale = api.progress(org, id);
  await assert.rejects(api.checkSession(), SessionChanged);
  assert.deepEqual(await api.session(), next.user);
  waiting.resolve(unchanged());
  await assert.rejects(stale, SessionChanged);
  await assert.rejects(api.place(intent), SessionChanged);
  await api.progress(org, id);
  assert.deepEqual(tags, [undefined, tag, undefined]);
});

test("an older reply cannot overwrite the latest approval or survive a new session", async () => {
  const waiting = Promise.withResolvers();
  const approved = 'W/"approved"';
  const replies = [progress(), waiting.promise, progress(true, approved), unchanged(approved),
    Response.json({ ...session, csrf: "renewed" }), progress(true, approved)];
  const tags = [];
  const api = await desk((path, init) => {
    if (path === submission.status_url) tags.push(init.headers["If-None-Match"]);
    return replies.shift();
  });
  await api.progress(org, id);
  const earlier = api.progress(org, id);
  await api.progress(org, id);
  waiting.resolve(unchanged());
  await earlier;
  assert.deepEqual(await api.progress(org, id), { status: 304, approved: true });
  await api.session();
  await api.progress(org, id);
  assert.deepEqual(tags, [undefined, tag, tag, approved, undefined]);
});

test("an invalid acceptance does not trigger a new write or a request to a receipt URL", async () => {
  const paths = [];
  const replies = [
    Response.json(submission, { status: 201 }),
    Response.json({ ...submission, status_url: "https://example.invalid/never/" }, { status: 202 }),
    progress(),
  ];
  const api = await desk((path) => { paths.push(path); return replies.shift(); });
  await assert.rejects(api.place(intent), OutcomeUnknown);
  assert.equal(paths.length, 1);
  const { body } = await api.place(intent);
  await api.progress(org, body.id);
  assert.equal(paths[2], submission.status_url);
});


test("conditional reads accept Chromium's empty 304 stream but reject a payload", async () => {
  let cancelled = false;
  const replies = [
    new ReadableStream({ start(controller) { controller.enqueue(new Uint8Array(0)); controller.close(); } }),
    new ReadableStream({
      start(controller) { controller.enqueue(new Uint8Array([1])); },
      cancel() { cancelled = true; },
    }),
  ];
  const client = await connectGenerated("orderRequests", orderRequests, operations, path =>
    path === "/openapi.json" ? Response.json(schema()) :
      { status: 304, ok: false, body: replies.shift(), headers: new Headers({ ETag: tag }) });
  const check = () => client.progress(org, id, {}, { "If-None-Match": tag });
  assert.deepEqual(await check(), { status: 304, headers: { ETag: tag }, body: undefined });
  await assert.rejects(check(), /Unexpected 304/);
  assert.equal(cancelled, true);
});

test("operation IDs alone select request and status shapes for a new consumer", async () => {
  const routes = { send: "shop.request_order", watch: "shop.order_progress" };
  const doc = schema();
  const pair = generatePair(doc, routes);
  const { nuages, operations: selected } = await import("data:text/javascript," + encodeURIComponent(pair.javascript));
  assert.deepEqual(selected, { send: operations.submit, watch: operations.progress });
  assert.match(pair.types, /export interface NuagesClient/);
  assert.match(pair.types, /202:/);
  assert.match(pair.types, /304:/);
  const replies = [Response.json(doc), Response.json(submission, { status: 202 }), progress(), unchanged()];
  const calls = [];
  const client = await connectGenerated(routes, nuages, selected, (url, init) => {
    calls.push({ url, ...init });
    return replies.shift();
  }, () => session.csrf);
  assert.deepEqual(await client.send(org, intent.body), { status: 202, body: submission });
  assert.equal((await client.watch(org, id)).headers.ETag, tag);
  assert.equal((await client.watch(org, id, {}, { "If-None-Match": tag })).status, 304);
  assert.equal(calls[1].method, "POST");
  assert.equal(calls[1].headers["X-CSRF-Token"], session.csrf);
  assert.equal(calls[2].url, submission.status_url);
  assert.equal(calls[3].headers["If-None-Match"], tag);
  assert.equal(replies.length, 0);
  for (const invalid of [{}, { watch: routes.send, second: routes.send },
      { "not a method": routes.watch }, { then: routes.watch }, { constructor: routes.watch }]) {
    assert.throws(() => generatePair(doc, invalid), /selection/);
  }
  const other = schema();
  const submit = other.paths[operations.submit.path].post;
  submit.responses[201] = submit.responses[202];
  assert.throws(() => generatePair(other, routes), /responses/);
  delete submit.responses[201];
  delete submit.responses[202];
  await assert.rejects(connectGenerated(routes, nuages, selected, () => Response.json(other)), /Regenerate/);
});

test("a model create operation may return a visible record or no representation", async () => {
  const doc = schema();
  const op = doc.paths[operations.submit.path].post;
  op.operationId = "receipts.create";
  op.responses[201] = op.responses[202];
  op.responses[204] = { description: "Not visible" };
  delete op.responses[200];
  delete op.responses[202];
  const routes = { create: "receipts.create" };
  const pair = generatePair(doc, routes);
  const { nuages, operations: selected } = await import("data:text/javascript," + encodeURIComponent(pair.javascript));
  assert.match(pair.types, /204: undefined/);
  const replies = [Response.json(doc), Response.json(submission, { status: 201 }), new Response(null, { status: 204 })];
  const client = await connectGenerated(routes, nuages, selected, () => replies.shift(), () => session.csrf);
  assert.deepEqual(await client.create(org, intent.body), submission);
  assert.equal(await client.create(org, intent.body), undefined);
});
