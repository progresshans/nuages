import { maxKey, select, profile } from "./openapi.js";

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

export class SessionChanged extends Error {}
export class OutcomeUnknown extends Error {}
export class InvalidInput extends Error {}

// Only the subset accepted by the generator. Preserve omitted keys,
// null and false. Integer keys travel as strings, even above 2^53.
function matches(value, rule) {
  if (rule.anyOf) return rule.anyOf.some(option => matches(value, option));
  const type = value === null ? "null" : Array.isArray(value) ? "array" :
    Number.isSafeInteger(value) ? "integer" : typeof value;
  if (![rule.type].flat().includes(type)) return false;
  if (rule.enum && !rule.enum.includes(value)) return false;
  switch (type) {
    case "string": {
      if (rule.pattern) {
        if (!/^[1-9][0-9]*$/.test(value)) return false;
        // Equal-length ASCII digits can be compared without losing precision.
        if (rule.not && value.length === maxKey.length && value > maxKey) return false;
      } else if (rule.not && value.includes("\0")) {
        return false;
      }
      if (rule.minLength === undefined && rule.maxLength === undefined) return true;
      const length = [...value].length;
      return !(length < rule.minLength || length > rule.maxLength);
    }
    case "integer": return !(value < rule.minimum || value > rule.maximum);
    case "array":
      return !(value.length < rule.minItems || value.length > rule.maxItems) &&
        value.every(item => matches(item, rule.items));
    case "object":
      const count = Object.keys(value).length;
      if (count < rule.minProperties || count > rule.maxProperties) return false;
      if (rule.required?.some(key => !Object.hasOwn(value, key))) return false;
      return Object.entries(value).every(([key, field]) =>
        Object.hasOwn(rule.properties, key)
          ? matches(field, rule.properties[key])
          : rule.additionalProperties !== false);
    default: return true;
  }
}

async function request(send, path, method, csrf, body, operation) {
  const responses = operation?.responses;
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
    for (const [name, value] of Object.entries(operation?.headers ?? {})) {
      if (response.headers.get(name) !== value) throw new Error(`Unexpected ${name} header`);
    }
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

// Path prefixes may move and an application may add languages. Other
// differences require deliberate regeneration before making any API calls.
function compatible(live, saved) {
  const candidate = { ...live, path: saved.path };
  const supported = saved.query.lang?.enum;
  const current = live.query.lang?.enum;
  if (supported && current && supported.every(language => current.includes(language))) {
    candidate.query = { ...live.query, lang: { ...live.query.lang, enum: supported } };
  }
  return JSON.stringify(candidate) === JSON.stringify(saved);
}

export async function connectGenerated(client, bind, operations, send, token = () => undefined) {
  const live = select(await request(send, "/openapi.json", "GET"), client);
  for (const [name, saved] of Object.entries(operations)) {
    if (!compatible(live[name], saved)) {
      throw new Error(`Regenerate the ${profile(client).title} client: ${name}`);
    }
  }
  return bind(async (name, { id, body, query }) => {
    const operation = live[name];
    let path = operation.path;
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
    return request(send, path, operation.method, token(), body, operation);
  });
}
