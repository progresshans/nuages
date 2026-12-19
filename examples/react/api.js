import { changes } from "./draft.js";

// This client needs only these six operations from the Board document.
const methods = {
  session: "GET",
  login: "POST",
  logout: "POST",
  articles_list: "GET",
  articles_detail: "GET",
  articles_update: "PATCH",
};

function routes(document) {
  if (!document.openapi?.startsWith("3.1.")) throw new Error("Expected OpenAPI 3.1");
  const paths = new Map();
  for (const [path, item] of Object.entries(document.paths)) {
    for (const [method, operation] of Object.entries(item)) {
      const name = operation?.operationId;
      if (!Object.hasOwn(methods, name)) continue;
      const detail = name === "articles_detail" || name === "articles_update";
      const fixed = detail ? path.replace("{id}", "") : path;
      if (
        paths.has(name) || method.toUpperCase() !== methods[name] ||
        !path.startsWith("/") || path.startsWith("//") || /[\\?#{}\s]/.test(fixed) ||
        (detail && !path.includes("{id}"))
      ) throw new Error(`Invalid operation: ${name}`);
      paths.set(name, path);
    }
  }
  for (const name of Object.keys(methods)) {
    if (!paths.has(name)) throw new Error(`Missing operation: ${name}`);
  }
  return paths;
}

export class Problem extends Error {
  constructor(status, problem) {
    super(problem.title || `HTTP ${status}`);
    this.status = status;
    this.code = problem.code;
    this.errors = problem.errors || [];
  }
}

function article({ id, title, content, author, published, version }) {
  return { id, title, content, author, published, version };
}

export async function connect(send = fetch) {
  let csrf;

  async function request(url, method = "GET", body) {
    const headers = { Accept: "application/json" };
    if (method !== "GET") {
      if (!csrf) throw new Error("Missing session");
      headers["X-CSRF-Token"] = csrf;
      if (body !== undefined) headers["Content-Type"] = "application/json";
    }
    const response = await send(url, {
      method, headers, credentials: "same-origin", mode: "same-origin",
      redirect: "error", cache: "no-store", body: JSON.stringify(body),
    });
    if (response.status === 204) return;
    const result = await response.json();
    if (!response.ok) throw new Problem(response.status, result);
    return result;
  }

  const paths = routes(await request("/openapi.json"));
  function call(name, { id, page, body } = {}) {
    let url = paths.get(name);
    if (id !== undefined) url = url.replace("{id}", encodeURIComponent(id));
    if (page !== undefined) url += "?" + new URLSearchParams({ page });
    return request(url, methods[name], body);
  }

  async function session() {
    csrf = undefined;
    const result = await call("session");
    csrf = result.csrf;
    return result.user;
  }

  return {
    session,
    async login(username, password) {
      await call("login", { body: { username, password } });
      return session();
    },
    async logout() {
      await call("logout");
      return session();
    },
    async list(page = 1) {
      const data = await call("articles_list", { page });
      return { page: data.page, hasNext: data.has_next, items: data.items.map(article) };
    },
    async detail(id) {
      return article(await call("articles_detail", { id }));
    },
    async update(base, draft) {
      const body = { ...changes(base, draft), version: base.version };
      return article(await call("articles_update", { id: base.id, body }));
    },
  };
}
