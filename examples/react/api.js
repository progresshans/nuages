import { board, operations } from "./board.generated.js";
import { changes } from "./draft.js";
import { connectGenerated, OutcomeUnknown, SessionChanged } from "./wire.js";
export { InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";

export class Pending extends Error {}

function article(value) {
  return Object.fromEntries(["id", "title", "content", "author", "published", "version"]
    .filter(key => Object.hasOwn(value, key))
    .map(key => [key, value[key]]));
}

export async function connect(send = fetch) {
  let csrf;
  let epoch = 0;
  const pending = new Set();
  const client = await connectGenerated("board", board, operations, send, () => csrf);

  async function once(target, action) {
    if (pending.has(target)) throw new Pending();
    pending.add(target);
    try {
      return await action();
    } finally {
      pending.delete(target);
    }
  }

  function invalidate() {
    epoch++;
    csrf = undefined;
  }

  async function current(action) {
    const started = epoch;
    try {
      const result = await action();
      if (started !== epoch) throw new SessionChanged();
      return result;
    } catch (error) {
      if (started !== epoch) throw new SessionChanged();
      if (error.status === 401 || error.code === "csrf_failed") invalidate();
      throw error;
    }
  }

  // A session transition invalidates both successful and failed reads already
  // in progress. Login and logout share a lock through the subsequent GET.
  function account(change) {
    return once("session", async () => {
      epoch++;
      let expected;
      if (change) {
        try {
          const result = await current(change);
          // Login returns the new session. Logout returns 204. A different
          // account on the follow-up GET must never inherit this screen.
          expected = result?.user?.id ?? null;
        } catch (error) {
          if (error instanceof OutcomeUnknown || error.status >= 500) invalidate();
          throw error;
        }
      }
      csrf = undefined;
      const state = await current(client.session);
      if (!state.csrf || (change && expected !== (state.user?.id ?? null))) throw new SessionChanged();
      csrf = state.csrf;
      return state.user;
    });
  }

  function read(action) {
    if (!csrf || pending.has("session")) throw new SessionChanged();
    return current(action);
  }

  return {
    invalidate,
    session: () => account(),
    async checkSession() {
      if (!csrf || pending.has("session")) return;
      const started = epoch;
      const latest = await client.session().catch(error => {
        if (started === epoch) throw error;
      });
      // A background check started before a login must not reset the new user.
      if (started !== epoch) return;
      if (latest.csrf !== csrf) {
        invalidate();
        throw new SessionChanged();
      }
    },
    login: (username, password) => account(() => client.login({ username, password })),
    logout: () => account(client.logout),
    async list(page = 1) {
      const data = await read(() => client.articles_list({ page }));
      return { page: data.page, hasNext: data.has_next, items: data.items.map(article) };
    },
    async detail(id) {
      return article(await read(() => client.articles_detail(id)));
    },
    update(base, draft) {
      return once(`article:${base.id}`, async () => {
        const body = { ...changes(base, draft), version: base.version };
        const row = await read(() => client.articles_update(base.id, body));
        return row === undefined ? undefined : article(row);
      });
    },
  };
}
