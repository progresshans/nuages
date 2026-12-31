import {
  amountPattern, digitsPattern, keyPattern, maxKey, nonBlankPattern, select, profile, uuidPattern,
} from "./openapi.js";

export class Problem extends Error {
  constructor(status, problem) {
    super(typeof problem?.title === "string" ? problem.title : `HTTP ${status}`);
    this.status = status;
    this.code = typeof problem?.code === "string" ? problem.code : "http_error";
    if (typeof problem?.request_id === "string") this.request_id = problem.request_id;
    this.errors = Array.isArray(problem?.errors) ? problem.errors.filter(error =>
      Array.isArray(error?.path) && error.path.every(part => typeof part === "string") &&
      typeof error.code === "string" &&
      (error.message === undefined || typeof error.message === "string")
    ) : [];
  }
}

export class SessionChanged extends Error {}
export class OutcomeUnknown extends Error {}
export class InvalidInput extends Error {
  constructor(field, path = [field]) {
    super(field);
    this.path = path;
  }
}

// Rust trim uses Unicode White_Space, which differs from JS trim for NEL
// and BOM. Scan only the edges, even for long runs of interior whitespace.
function trimText(value) {
  const space = /\p{White_Space}/u;
  let first = 0;
  let last = value.length;
  while (first < last && space.test(value[first])) first++;
  while (last > first && space.test(value[last - 1])) last--;
  return value.slice(first, last);
}

// Return the first invalid input path, matching the server's string indices.
// Only fixed, reviewed patterns are executed. Keys and amounts stay strings.
function invalid(value, rule, path = []) {
  if (rule.anyOf) return rule.anyOf.some(option => !invalid(value, option, path)) ? undefined : path;
  const type = value === null ? "null" : Array.isArray(value) ? "array" :
    Number.isSafeInteger(value) ? "integer" : typeof value;
  if (![rule.type].flat().includes(type)) return path;
  if (type === "string" && rule["x-empty-as-null"] &&
      (rule["x-trim"] ? trimText(value) : value) === "") {
    // A separate raw limit is checked before conversion on the server.
    if ((rule.else || rule["x-custom-normalization"]) && [...value].length > rule.maxLength) return path;
    return invalid(null, rule, path);
  }
  if (type === "string" && rule["x-trim"] && !rule["x-custom-normalization"]) {
    // Preserve the original request for the server to bind. A conditional
    // schema may also impose a separate outer limit on the raw spelling.
    const trimmed = trimText(value);
    if (rule.else) {
      if (invalid(trimmed, { type: "string", ...rule.else }, path)) return path;
    } else {
      value = trimmed;
    }
  }
  if (rule.enum && !rule.enum.includes(value)) return path;
  switch (type) {
    case "string": {
      if (rule.pattern === keyPattern) {
        if (!/^[1-9][0-9]*$/.test(value)) return path;
        if (rule.not && value.length === maxKey.length && value > maxKey) return path;
      } else {
        if (rule.not && value.includes("\0")) return path;
        if (rule.pattern === amountPattern && !/^(0|[1-9][0-9]*)$/.test(value)) return path;
        if (rule.pattern === digitsPattern && !/^[0-9]+$/.test(value)) return path;
        if (rule.pattern === uuidPattern &&
            !/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)) return path;
        if (rule.pattern === nonBlankPattern && !/[^\s\u0085]|\uFEFF/u.test(value)) return path;
      }
      if (rule.minLength !== undefined || rule.maxLength !== undefined) {
        const length = [...value].length;
        if (length < rule.minLength || length > rule.maxLength) return path;
      }
      break;
    }
    case "integer":
      if (value < rule.minimum || value > rule.maximum) return path;
      break;
    case "array":
      if (value.length < rule.minItems || value.length > rule.maxItems) return path;
      for (let i = 0; i < value.length; i++) {
        const issue = invalid(value[i], rule.items, [...path, String(i)]);
        if (issue) return issue;
      }
      break;
    case "object": {
      for (const key of rule.required ?? []) {
        if (!Object.hasOwn(value, key)) return [...path, key];
      }
      const keys = Object.keys(value);
      if (keys.length < rule.minProperties || keys.length > rule.maxProperties) return path;
      for (const key of keys) {
        if (!Object.hasOwn(rule.properties, key)) {
          if (rule.additionalProperties === false) return [...path, key];
          continue;
        }
        const issue = invalid(value[key], rule.properties[key], [...path, key]);
        if (issue) return issue;
      }
    }
  }
}

// A conditional client sends one previously observed entity tag. No
// wildcard, arbitrary request header or caller-provided URL is needed.
function entityTag(value) {
  return typeof value === "string" && /^(?:W\/)?"[\x21\x23-\x7e]*"$/.test(value);
}

function condition(headers) {
  if (!headers || typeof headers !== "object" || Array.isArray(headers) ||
      Object.keys(headers).some(key => key !== "If-None-Match")) throw new InvalidInput("headers");
  if (!Object.hasOwn(headers, "If-None-Match")) return;
  const tag = headers["If-None-Match"];
  if (!entityTag(tag)) throw new InvalidInput("headers", ["If-None-Match"]);
  return tag;
}

// Chromium can expose an empty ReadableStream for an HTTP 304 even
// though new Response(null, { status: 304 }) has no body. Check actual
// bytes, without retaining an unexpected payload or parsing it as JSON.
async function emptyBody(body) {
  if (body === null) return true;
  const reader = body.getReader();
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return true;
      if (value.byteLength) {
        await reader.cancel();
        return false;
      }
    }
  } finally {
    reader.releaseLock();
  }
}

async function request(send, path, method, csrf, body, operation, previous) {
  const responses = operation?.responses;
  const write = method !== "GET";
  const headers = { Accept: "application/json, application/problem+json" };
  if (previous !== undefined) headers["If-None-Match"] = previous;
  if (write) {
    if (typeof csrf !== "string" || !/^[\x21-\x7e]+$/.test(csrf)) throw new SessionChanged();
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
    let tag;
    if (operation?.conditional && (response.status === 200 || response.status === 304)) {
      tag = response.headers.get("ETag");
      if (!entityTag(tag)) throw new Error("Expected an ETag");
    }
    // Fetch reports 304 as !ok. It carries no JSON, including on a hit.
    if (response.status === 304) {
      if (!operation?.conditional || !previous ||
          tag.replace(/^W\//, "") !== previous.replace(/^W\//, "") ||
          !(await emptyBody(response.body))) {
        throw new Error("Unexpected 304 response");
      }
      return { status: 304, headers: { ETag: tag }, body: undefined };
    }
    if (!response.ok) {
      const detail = await response.json();
      if (typeof detail?.code !== "string" || (detail.status !== undefined && detail.status !== response.status)) {
        throw new Error("Unexpected problem response");
      }
      const problem = new Problem(response.status, detail);
      if (response.status === 429 || response.status === 503) {
        // Preserve both delay-seconds and HTTP dates. The caller decides when to retry.
        const retry = response.headers.get("Retry-After");
        if (retry) problem.retry_after = retry;
      }
      throw problem;
    }
    if (responses && !Object.hasOwn(responses, response.status)) throw new Error("Unexpected HTTP status");
    if (response.status === 204) return;
    const result = await response.json();
    if (responses && invalid(result, responses[response.status])) throw new Error("Unexpected response shape");
    if (operation?.conditional) return { status: response.status, headers: { ETag: tag }, body: result };
    return operation?.withStatus ? { status: response.status, body: result } : result;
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
  if (Object.keys(live).length !== Object.keys(operations).length) {
    throw new Error(`Regenerate the ${profile(client).title} client: operation selection`);
  }
  for (const [name, saved] of Object.entries(operations)) {
    if (!Object.hasOwn(live, name) || !compatible(live[name], saved)) {
      throw new Error(`Regenerate the ${profile(client).title} client: ${name}`);
    }
  }
  return bind(async (name, { org, id, body, query = {}, headers = {} }) => {
    const operation = live[name];
    let path = operation.path;
    for (const [key, value] of [["org", org], ["id", id]]) {
      if (!operation[key]) continue;
      if (invalid(value, operation[key])) throw new InvalidInput(key);
      path = path.replace("{" + key + "}", encodeURIComponent(value));
    }
    if (operation.body) {
      const issue = invalid(body, operation.body);
      if (issue) throw new InvalidInput("body", issue);
    }
    const params = new URLSearchParams();
    if (!query || typeof query !== "object" || Array.isArray(query)) throw new InvalidInput("query");
    for (const [key, value] of Object.entries(query)) {
      if (!Object.hasOwn(operation.query, key)) throw new InvalidInput("query", [key]);
      const issue = invalid(value, operation.query[key], [key]);
      if (issue) throw new InvalidInput("query", issue);
      if (Array.isArray(value)) {
        for (const item of value) params.append(key, item);
      } else params.append(key, value);
    }
    for (const key of operation.requiredQuery ?? []) {
      if (!params.has(key)) throw new InvalidInput("query", [key]);
    }
    if (params.size) path += "?" + params;
    const previous = operation.conditional ? condition(headers) : undefined;
    return request(send, path, operation.method, token(), body, operation, previous);
  });
}
