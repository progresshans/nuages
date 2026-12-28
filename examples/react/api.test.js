import assert from "node:assert/strict";
import test from "node:test";
import { connect, InvalidInput, OutcomeUnknown, Pending, Problem, SessionChanged } from "./api.js";
import { schema } from "./fixture.js";
import { changes, editable, rebase } from "./draft.js";

test("the document selects URLs and login rotates the token before editing", async () => {
  const account = { id: "4", username: "writer" };
  const post = {
    id: "9007199254740993", version: 2, author: account,
    title: "Old", content: "Text", published: false,
  };
  const replies = [
    Response.json(schema()),
    Response.json({ user: null, csrf: "guest" }),
    Response.json({ user: account, csrf: "login-response" }),
    Response.json({ user: account, csrf: "author" }),
    Response.json({ items: [post], page: 2, has_next: false }),
    Response.json({ code: "stale_version" }, { status: 409 }),
    Response.json({ ...post, version: 3 }),
    new Response(null, { status: 204 }),
    Response.json({ user: null, csrf: "new-guest" }),
  ];
  const calls = [];
  const api = await connect((url, options) => {
    calls.push({ url, ...options });
    return replies.shift();
  });
  assert.equal(await api.session(), null);
  assert.deepEqual(await api.login("writer", "example"), account);
  const [row] = (await api.list(2)).items;
  const draft = { title: "New", content: "Body", published: true, version: 100 };
  await assert.rejects(api.update(row, draft), e => e instanceof Problem && e.status === 409 && e.code === "stale_version");
  assert.equal((await api.detail(row.id)).version, 3);
  assert.equal(await api.logout(), null);

  assert.equal(calls[2].headers["X-CSRF-Token"], "guest");
  assert.equal(calls[4].url, "/v1/posts/?page=2");
  assert.equal(calls[5].method, "PATCH");
  assert.equal(calls[5].headers["X-CSRF-Token"], "author");
  assert.equal(calls[5].url, "/v1/posts/9007199254740993/");
  assert.deepEqual(JSON.parse(calls[5].body), { title: "New", content: "Body", version: 2 });
  assert.equal(calls[6].method, "GET");
  assert.equal(calls[6].url, calls[5].url);
  assert.equal(calls[7].url, "/v1/logout/");
  assert.equal(calls[7].headers["X-CSRF-Token"], "author");
  assert.equal(calls[7].body, undefined);
  assert.equal(calls.at(-1).url, "/v1/session/");
  assert.ok(calls.every(call => call.credentials === "same-origin" && call.redirect === "error"));
});

test("login problems carry Retry-After only for 429 and 503 and never replay credentials", async () => {
  const date = "Wed, 21 Oct 2037 07:28:00 GMT";
  for (const [status, header, expected] of [
    [429, "0", "0"], [503, date, date], [503, null, undefined], [409, "15", undefined],
  ]) {
    const calls = [];
    const api = await connect((url, init) => {
      if (url === "/openapi.json") return Response.json(schema());
      if (url === "/v1/session/") return Response.json({ user: null, csrf: "guest" });
      calls.push([init.method, url]);
      const headers = header === null ? {} : { "Retry-After": header };
      return Response.json({ code: "busy", status, retry_after: "99" }, { status, headers });
    });
    await api.session();
    await assert.rejects(api.login("reader", "example"), error => {
      assert.ok(error instanceof Problem);
      assert.equal(error.status, status);
      assert.equal(error.retry_after, expected);
      return true;
    });
    assert.deepEqual(calls, [["POST", "/v1/login/"]]);
  }
});

test("a missing or off-origin login operation fails before accepting credentials", async () => {
  const invalid = schema();
  const login = invalid.paths["/v1/login/"];
  delete invalid.paths["/v1/login/"];
  await assert.rejects(connect(() => Response.json(invalid)), /Missing operation/);
  invalid.paths["//outside.invalid/login/"] = login;
  await assert.rejects(connect(() => Response.json(invalid)), /Unsupported Board contract/);
});

test("a body-only edit keeps the other tab’s title and sends only the body on both versions", async () => {
  const base = { id: "17", version: 1, title: "Original", content: "Before" };
  const draft = { title: base.title, content: "After", version: 999, review_note: "private" };
  const server = { ...base, title: "New title", version: 2 };
  const replies = [
    Response.json(schema()),
    Response.json({ user: { id: "2", username: "writer" }, csrf: "session" }),
    Response.json({ code: "stale_version" }, { status: 409 }),
    Response.json(server),
    Response.json({ ...server, content: draft.content, version: 3 }),
  ];
  const writes = [];
  const api = await connect((url, options) => {
    if (options.method === "PATCH") writes.push(JSON.parse(options.body));
    return replies.shift();
  });
  await api.session();
  await assert.rejects(api.update(base, draft), err => err.code === "stale_version");
  const latest = await api.detail(base.id);
  const merged = rebase(base, draft, latest);
  assert.deepEqual(merged, { conflicts: [], draft: { title: "New title", content: "After" } });
  assert.deepEqual(writes, [{ version: 1, content: "After" }]);
  const saved = await api.update(latest, merged.draft);
  assert.equal(saved.title, server.title);
  assert.deepEqual(writes[1], { version: 2, content: "After" });
});

test("each competing edit needs an explicit choice before a draft can be saved", () => {
  const base = { title: "Base title", content: "Base text" };
  const mine = { title: "My title", content: "My text" };
  const latest = { title: "Their title", content: "Their text" };
  assert.deepEqual(rebase(base, mine, latest), { conflicts: ["title", "content"], draft: null });
  assert.equal(rebase(base, mine, latest, { title: "mine" }).draft, null);
  const resolved = rebase(base, mine, latest, { title: "mine", content: "server" });
  assert.deepEqual(resolved.draft, { title: mine.title, content: latest.content });
  assert.deepEqual(changes(latest, resolved.draft), { title: mine.title });
  const serverOnly = rebase(base, mine, latest, { title: "server", content: "server" });
  assert.deepEqual(changes(latest, serverOnly.draft), {});
  const newer = { ...latest, title: "Third edit" };
  assert.equal(rebase(latest, resolved.draft, newer).draft, null);
});

test("identical edits need no overwrite and untouched fields always use the latest value", () => {
  const base = { title: "A", content: "One" };
  const latest = { title: "B", content: "Two" };
  const merged = rebase(base, { title: "B", content: "One" }, latest);
  assert.deepEqual(merged, { conflicts: [], draft: latest });
  assert.deepEqual(changes(latest, merged.draft), {});
});

const base = { id: "11", title: "Base", content: "Text", version: 1 };
const session = { user: { id: "2", username: "writer" }, csrf: "writer-session" };

async function signedIn(send) {
  const initial = [Response.json(schema()), Response.json(session)];
  const api = await connect((url, options) => initial.shift() || send(url, options));
  await api.session();
  return api;
}

test("reject a second save to the same post until the first settles, without blocking other posts", async () => {
  const first = Promise.withResolvers();
  const calls = [];
  const api = await signedIn((url, options) => {
    calls.push({ url, ...options });
    return calls.length === 1 ? first.promise : Response.json({ ...base, id: "12", version: 2 });
  });
  const save = api.update(base, { title: "Once" });
  await assert.rejects(api.update(base, { title: "Again" }), Pending);
  const other = await api.update({ ...base, id: "12" }, { title: "Parallel" });
  assert.equal(other.id, "12");
  assert.deepEqual(calls.map(call => call.url), ["/v1/posts/11/", "/v1/posts/12/"]);
  first.resolve(new Response(null, { status: 204 }));
  assert.equal(await save, undefined); // committed and no longer readable
  assert.equal(calls.length, 2);
});

test("uncertain writes are never replayed and server conflicts remain distinct", async () => {
  const replies = [
    () => { throw new TypeError("lost connection"); },
    () => Response.json({ status: 503 }, { status: 503, headers: { "Retry-After": "3" } }),
    () => Response.json({ code: "commit_unknown" }, { status: 500 }),
    () => Response.json({ ...base, version: 2 }),
  ];
  const api = await signedIn(() => replies.shift()());
  await assert.rejects(api.update(base, { content: "After" }), OutcomeUnknown);
  assert.equal(replies.length, 3);
  await assert.rejects(api.update(base, { content: "After" }), OutcomeUnknown);
  assert.equal(replies.length, 2);
  await assert.rejects(api.update(base, { content: "After" }), err =>
    err instanceof Problem && err.code === "commit_unknown");
  assert.equal(replies.length, 1);
  assert.equal((await api.detail(base.id)).version, 2);
});

test("the account lock covers the refresh and late results cannot cross an account change", async () => {
  const lateList = Promise.withResolvers();
  const latePatch = Promise.withResolvers();
  const refreshed = Promise.withResolvers();
  const requests = [];
  const api = await signedIn((url, options) => {
    requests.push({ url, ...options });
    if (url === "/v1/logout/") return new Response(null, { status: 204 });
    if (url === "/v1/session/") return refreshed.promise;
    return options.method === "PATCH" ? latePatch.promise : lateList.promise;
  });
  const list = api.list();
  const patch = api.update(base, { title: "Old account" });
  const logout = api.logout();
  await assert.rejects(api.logout(), Pending);
  await assert.rejects(api.login("writer", "password"), Pending);
  await assert.rejects(api.detail(base.id), SessionChanged);
  refreshed.resolve(Response.json({ user: null, csrf: "new" }));
  assert.equal(await logout, null);
  lateList.resolve(Response.json({ items: [base], page: 1, has_next: false }));
  latePatch.resolve(Response.json({ code: "stale_version" }, { status: 409 }));
  await assert.rejects(list, SessionChanged);
  await assert.rejects(patch, SessionChanged);
  assert.deepEqual(requests.map(r => r.method), ["GET", "PATCH", "POST", "GET"]);
});

test("another tab can invalidate a pending session without restoring its CSRF token", async () => {
  const late = Promise.withResolvers();
  let calls = 0;
  const api = await signedIn(() => { calls++; return late.promise; });
  const refresh = api.session();
  api.invalidate();
  late.resolve(Response.json(session));
  await assert.rejects(refresh, SessionChanged);
  await assert.rejects(api.update(base, { content: "After" }), SessionChanged);
  assert.equal(calls, 1);
});

test("generated parameters, body and response constraints protect typed Board boundaries", async () => {
  let calls = 0;
  const api = await signedIn(() => {
    calls++;
    if (calls === 1) return Response.json({ id: base.id, review_note: null, published: false });
    return Response.json({ ...base, id: Number.MAX_SAFE_INTEGER + 1 });
  });
  for (const id of ["../login", "0", "1/2", "1?key", "92233720368547758070", 4]) {
    await assert.rejects(api.detail(id), InvalidInput);
  }
  for (const page of [0, -1, "1", 1.5, 4294967296]) await assert.rejects(api.list(page), InvalidInput);
  await assert.rejects(api.update(base, {}), InvalidInput);
  await assert.rejects(api.update(base, { title: "제".repeat(121) }), InvalidInput);
  await assert.rejects(api.update({ ...base, version: 0 }, { title: "Title" }), InvalidInput);
  assert.equal(calls, 0);
  assert.deepEqual(await api.detail(base.id), { id: base.id, published: false });
  await assert.rejects(api.detail(base.id), /Unexpected response shape/);
});

test("duplicate login attempts are blocked and expired CSRF cannot be reused", async () => {
  const pendingLogin = Promise.withResolvers();
  let calls = 0;
  const api = await signedIn(() => { calls++; return pendingLogin.promise; });
  const first = api.login("writer", "one");
  await assert.rejects(api.login("writer", "two"), Pending);
  pendingLogin.resolve(Response.json({ code: "csrf_failed" }, { status: 403 }));
  await assert.rejects(first, err => err.code === "csrf_failed");
  await assert.rejects(api.login("writer", "three"), SessionChanged);
  assert.equal(calls, 1);
});

test("visibility checks preserve a current edit and invalidate a changed browser session", async () => {
  const replies = [Response.json(session), Response.json({ ...session, csrf: "other" })];
  const api = await signedIn(() => replies.shift());
  await api.checkSession();
  await assert.rejects(api.checkSession(), SessionChanged);
  await assert.rejects(api.list(), SessionChanged);
  assert.deepEqual(replies, []);
});

test("omitted policy fields never make a row editable", () => {
  const row = { ...base, author: session.user, published: false };
  assert.equal(editable(row, session.user), true);
  assert.equal(editable({ ...row, published: true }, session.user), false);
  assert.equal(editable(row, { id: "99" }), false);
  for (const field of Object.keys(row)) {
    const partial = { ...row };
    delete partial[field];
    assert.equal(editable(partial, session.user), false);
  }
});

test("a delayed visibility check cannot invalidate a newer login", async () => {
  const old = Promise.withResolvers();
  const fresh = { user: { id: "88", username: "other" }, csrf: "other" };
  const replies = [old.promise, Response.json(fresh), Response.json(fresh), Response.json(base)];
  const api = await signedIn(() => replies.shift());
  const check = api.checkSession();
  assert.deepEqual(await api.login("other", "example"), fresh.user);
  old.resolve(Response.json(session));
  await check;
  assert.equal((await api.detail(base.id)).title, "Base");
});

test("an unexpected account after login is never used for a subsequent edit", async () => {
  const replies = [
    Response.json(session),
    Response.json({ user: { id: "88", username: "other" }, csrf: "other" }),
  ];
  const api = await signedIn(() => replies.shift());
  await assert.rejects(api.login("writer", "example"), SessionChanged);
  await assert.rejects(api.update(base, { title: "After" }), SessionChanged);
  assert.equal(replies.length, 0);
});
