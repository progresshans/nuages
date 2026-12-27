import test from "node:test";
import assert from "node:assert/strict";
import { estimate, lineIssue, money, orderIntent, positive, stepQuantity } from "./checkout.js";
import { Pending } from "./browser-session.js";
import { InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";
import { connectShop } from "./shop-api.js";
import { clientSchema } from "./fixture.js";
import { operations } from "./shop.generated.js";

const buyer = { id: "7", username: "buyer" };
const org = "9007199254740993";
const product = {
  id: "9007199254740995", code: "NOTE-A5", name: "A5 Notebook", currency: "KRW",
  price_minor: "4800", stock: "8", category: null, tags: [],
};
const item = { product, quantity: "3" };
const order = {
  organization_id: org, id: "9007199254740997", currency: "KRW", total_minor: "14400", has_image: false,
  lines: [{
    product_id: product.id, code: product.code, name: product.name, unit_price_minor: "4800",
    quantity: "3", subtotal_minor: "14400",
  }],
};
const account = { user: buyer, csrf: "buyer-session" };

test("both quantity buttons step exactly within the positive i64 range", () => {
  assert.equal(stepQuantity("2", -1), "1");
  assert.equal(stepQuantity("1", -1), null);
  assert.equal(stepQuantity("9007199254740993", 1), "9007199254740994");
  assert.equal(stepQuantity("9223372036854775807", -1), "9223372036854775806");
  assert.equal(stepQuantity("9223372036854775807", 1), null);
  assert.equal(stepQuantity("", 1), null);
});

test("checkout quantities, prices and identifiers do not round through a JS number", () => {
  assert.equal(positive("9223372036854775807"), true);
  for (const value of ["0", "01", "-1", "1.2", "1e3", " 1", 1, "9223372036854775808"]) {
    assert.equal(positive(value), false);
  }
  const expensive = { ...product, price_minor: "9007199254740993" };
  assert.deepEqual(estimate([{ product: expensive, quantity: "2" }, item]),
    { currency: "KRW", minor: "18014398509496386" });
  assert.match(money("9007199254740993", "USD", "en"), /90,071,992,547,409\.93/);
  assert.match(money("14400", "KRW", "ko"), /14,400$/);
  assert.match(money("7", "KWD", "en"), /0\.007$/);
  assert.equal(estimate([{ product, quantity: "" }]).minor, null);
  assert.equal(estimate([item, { product: { ...product, currency: "USD" }, quantity: "1" }]).mixed, true);
});

test("freeze the submitted body and issue a fresh key for a changed or new order", () => {
  let seq = 0;
  const key = () => "intent-" + ++seq;
  const rows = [{ ...item }];
  const saved = orderIntent(buyer.id, org, rows, null, key);
  rows[0].quantity = "4";
  assert.deepEqual(saved.body.lines, [{ product_id: product.id, quantity: "3" }]);
  assert.throws(() => { saved.body.lines[0].quantity = "7"; }, TypeError);
  assert.equal(orderIntent(buyer.id, org, [item], saved, key), saved);
  for (const fresh of [
    orderIntent(buyer.id, org, rows, saved, key),
    orderIntent(buyer.id, org, [item], null, key),
    orderIntent(buyer.id, "1", [item], saved, key),
    orderIntent("8", org, [item], saved, key),
  ]) assert.notEqual(fresh.body.idempotency_key, saved.body.idempotency_key);
  assert.throws(() => orderIntent(buyer.id, org, [item, { product, quantity: "00" }]), error =>
    error instanceof InvalidInput && lineIssue(error, 1)?.path[2] === "quantity" && !lineIssue(error, 0));
});

async function store(respond, initial = account) {
  const opening = [Response.json(clientSchema("shop", operations)), Response.json(initial)];
  const api = await connectShop((path, init) => opening.shift() ?? respond(path, init));
  assert.deepEqual(await api.session(), initial.user);
  return api;
}

test("order response loss needs manual replay using one immutable request and the rotated session", async () => {
  const writes = [];
  const waiting = Promise.withResolvers();
  const replies = [
    () => Response.json(account), () => Response.json(account),
    () => waiting.promise, () => Response.json(order, { status: 200 }),
    () => Response.json({ page: 1, has_next: false, items: [order] }),
  ];
  const api = await store((path, init) => {
    if (init.method === "POST") writes.push({ path, init });
    return replies.shift()();
  }, { user: null, csrf: "guest-session" });
  assert.deepEqual(await api.login("buyer", "example"), buyer);
  const request = orderIntent(buyer.id, org, [item]);
  const sending = api.place(request, "en");
  await assert.rejects(api.place(request), Pending);
  waiting.reject(new TypeError("connection lost"));
  await assert.rejects(sending, OutcomeUnknown);
  assert.equal(writes.length, 2);
  assert.deepEqual(await api.place(request, "en"), { status: 200, body: order });
  assert.equal(writes[0].init.headers["X-CSRF-Token"], "guest-session");
  assert.equal(writes[1].init.headers["X-CSRF-Token"], account.csrf);
  assert.ok(writes[1].path.includes(org));
  assert.equal(writes[1].init.body, writes[2].init.body);
  assert.deepEqual((await api.orders(org, { page: 1 })).items, [order]);
});

test("show the exact server row for rejection and never transfer a checkout to another buyer", async () => {
  const calls = [];
  const replies = [
    Response.json({ items: [product], has_next: false, page: 1 }),
    Response.json({ code: "validation", errors: [
      { path: ["lines", "1", "quantity"], code: "invalid_quantity", message: "Check the total." },
    ] }, { status: 422 }),
    Response.json({ code: "insufficient_stock" }, { status: 409 }),
    Response.json(order, { status: 201 }),
    new Response(null, { status: 204 }),
    Response.json({ user: null, csrf: "signed-out" }),
    Response.json({ user: { id: "9", username: "other" }, csrf: "other-login" }),
    Response.json({ user: { id: "9", username: "other" }, csrf: "other-session" }),
  ];
  const api = await store((path, init) => { calls.push({ path, init }); return replies.shift(); });
  assert.equal((await api.products(org)).items[0].id, product.id);
  const attempt = orderIntent(buyer.id, org, [item, { product, quantity: "9223372036854775807" }]);
  await assert.rejects(api.place(attempt), error => error instanceof Problem &&
    lineIssue(error, 1)?.message === "Check the total." && !lineIssue(error, 0));
  const corrected = orderIntent(buyer.id, org, [item], attempt);
  await assert.rejects(api.place(corrected), error => error.code === "insufficient_stock");
  assert.deepEqual(await api.place(corrected), { status: 201, body: order });
  assert.notEqual(calls[1].init.body, calls[2].init.body);
  assert.equal(calls[2].init.body, calls[3].init.body);
  await api.logout();
  await assert.rejects(api.place(corrected), SessionChanged);
  await api.login("other", "example");
  await assert.rejects(api.place(corrected), SessionChanged);
  assert.equal(calls.length, 8);
});
