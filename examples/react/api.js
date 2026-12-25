import { board, operations } from "./board.generated.js";
import { changes } from "./draft.js";
import { select } from "./openapi.js";

export class Problem extends Error {
  constructor(status, problem) {
    super(typeof problem.title === "string" ? problem.title : `HTTP ${status}`);
    this.status = status;
    this.code = problem.code;
    this.errors = Array.isArray(problem.errors) ? problem.errors.filter(error =>
      Array.isArray(error?.path) && error.path.every(part => typeof part === "string") &&
      typeof error.code === "string" && (!error.message || typeof error.message === "string")
    ) : [];
  }
}

export class Pending extends Error {}
export class SessionChanged extends Error {}
export class OutcomeUnknown extends Error {}
export class InvalidInput extends Error {}

// Only the subset accepted by the Board generator. Preserve omitted keys,
// null and false. Integer keys travel as strings, even above 2^53.
function matches(value, rule) {
  if (rule.anyOf) return rule.anyOf.some(option => matches(value, option));
  const type = value === null ? "null" : Array.isArray(value) ? "array" :
    Number.isSafeInteger(value) ? "integer" : typeof value;
  if (![rule.type].flat().includes(type)) return false;
  if (rule.enum && !rule.enum.includes(value)) return false;
  switch (type) {
    case "string": {
      if (rule.pattern && !/^[1-9][0-9]*$/.test(value)) return false;
      if (rule.minLength === undefined && rule.maxLength === undefined) return true;
      const length = [...value].length;
      return !(length < rule.minLength || length > rule.maxLength);
    }
    case "integer": return !(value < rule.minimum || value > rule.maximum);
    case "array": return value.every(item => matches(item, rule.items));
    case "object":
      if (Object.keys(value).length < rule.minProperties) return false;
      if (rule.required?.some(key => !Object.hasOwn(value, key))) return false;
      return Object.entries(value).every(([key, field]) =>
        Object.hasOwn(rule.properties, key)
          ? matches(field, rule.properties[key])
          : rule.additionalProperties !== false);
    default: return true;
  }
}

async function request(send, path, method, csrf, body, responses) {
  const write = method !== "GET";
  const headers = { Accept: "application/json, application/problem+json" };
  if (write) {
    if (!csrf) throw new SessionChanged();
    headers["X-CSRF-Token"] = csrf;
    if (body !== undefined) headers["Content-Type"] = "application/json";
  }
  try {
    const response = await send(path, {
      method, headers, credentials: "same-origin", mode: "same-origin",
      redirect: "error", cache: "no-store", body: JSON.stringify(body),
    });
    if (!response.ok) throw new Problem(response.status, await response.json());
    if (responses && !Object.hasOwn(responses, response.status)) throw new Error("Unexpected HTTP status");
    if (response.status === 204) return;
    const result = await response.json();
    if (responses && !matches(result, responses[response.status])) throw new Error("Unexpected response shape");
    return result;
  } catch (error) {
    // The server may have committed even if the response was lost or malformed.
    if (write && !(error instanceof Problem)) throw new OutcomeUnknown();
    throw error;
  }
}

function article(value) {
  return Object.fromEntries(["id", "title", "content", "author", "published", "version"]
    .filter(key => Object.hasOwn(value, key))
    .map(key => [key, value[key]]));
}

export async function connect(send = fetch) {
  const live = select(await request(send, "/openapi.json", "GET"));
  for (const [name, operation] of Object.entries(operations)) {
    // A compatible deployment may use another path prefix. Never submit
    // credentials if the method, session requirements or shapes have drifted.
    if (JSON.stringify({ ...live[name], path: operation.path }) !== JSON.stringify(operation)) {
      throw new Error(`Regenerate the Board client: ${name}`);
    }
  }

  let csrf;
  let epoch = 0;
  const pending = new Set();
  const client = board(async (name, { id, body, query }) => {
    const operation = operations[name];
    let path = live[name].path;
    if (operation.id) {
      if (!matches(id, operation.id)) throw new InvalidInput("id");
      path = path.replace("{id}", encodeURIComponent(id));
    }
    if (operation.body && !matches(body, operation.body)) throw new InvalidInput("body");
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (!Object.hasOwn(operation.query, key) || !matches(value, operation.query[key])) {
        throw new InvalidInput("query");
      }
      params.set(key, value);
    }
    if (params.size) path += "?" + params;
    return request(send, path, operation.method, csrf, body, operation.responses);
  });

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
