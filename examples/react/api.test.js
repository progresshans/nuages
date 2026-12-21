import assert from "node:assert/strict";
import test from "node:test";
import { connect, Problem } from "./api.js";
import { changes, rebase } from "./draft.js";

function schema() {
  return {
    openapi: "3.1.1",
    paths: {
      "/v1/session/": { get: { operationId: "session" } },
      "/v1/login/": { post: { operationId: "login" } },
      "/v1/logout/": { post: { operationId: "logout" } },
      "/v1/posts/": { get: { operationId: "articles_list" } },
      "/v1/posts/{id}/": {
        get: { operationId: "articles_detail" },
        patch: { operationId: "articles_update" },
      },
    },
  };
}

test("the document selects URLs and login rotates the token before editing", async () => {
  const account = { id: "4", username: "writer" };
  const post = {
    id: "9007199254740993", version: 2, author: account,
    title: "Old", content: "Text", published: false,
  };
  const replies = [
    Response.json(schema()),
    Response.json({ user: null, csrf: "guest" }),
    Response.json(account),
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

test("a missing or off-origin login operation fails before accepting credentials", async () => {
  const invalid = schema();
  const login = invalid.paths["/v1/login/"];
  delete invalid.paths["/v1/login/"];
  await assert.rejects(connect(() => Response.json(invalid)), /Missing operation/);
  invalid.paths["//outside.invalid/login/"] = login;
  await assert.rejects(connect(() => Response.json(invalid)), /Invalid operation/);
});

test("a body-only edit keeps the other tab’s title and sends only the body on both versions", async () => {
  const base = { id: "17", version: 1, title: "Original", content: "Before" };
  const draft = { title: base.title, content: "After", version: 999, review_note: "private" };
  const server = { ...base, title: "New title", version: 2 };
  const replies = [
    Response.json(schema()),
    Response.json({ user: { id: "2" }, csrf: "session" }),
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
