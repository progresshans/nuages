// Only these app-owned aliases become JavaScript identifiers. A server can
// describe a new URL or shape, never add an operation to the application.
const session = { method: "GET", access: "public" };
const desk = {
  session,
  login: { method: "POST", body: ["username", "password"], access: "session" },
  logout: { method: "POST", success: "204", access: "session" },
  products: { method: "GET", id: "shop.products", org: true, paged: true, access: "session" },
  orders: { method: "GET", id: "shop.orders", org: true, paged: true, access: "session" },
};
const clients = {
  board: {
    title: "Board",
    methods: {
      session: { method: "GET" },
      login: { method: "POST", body: ["username", "password"] },
      logout: { method: "POST", success: "204" },
      articles_list: { method: "GET", paged: true },
      articles_detail: { method: "GET", key: true },
      articles_update: { emptyWhenHidden: true, method: "PATCH", key: true, body: ["version"], conflict: true },
    },
  },
  shop: {
    title: "Shop",
    methods: {
      ...desk,
      place: {
        method: "POST", id: "shop.place", org: true, body: ["idempotency_key", "lines"],
        access: "session", conflict: true, additionalSuccess: "201",
      },
    },
  },
  orderRequests: {
    title: "OrderRequests",
    methods: {
      ...desk,
      submit: {
        method: "POST", id: "shop.request_order", org: true, body: ["idempotency_key", "lines"],
        access: "session", conflict: true, additionalSuccess: "202",
      },
      progress: {
        method: "GET", id: "shop.order_progress", org: true, key: true,
        access: "session", conditional: true,
      },
    },
  },
  agenda: {
    title: "Agenda",
    methods: {
      session,
      inquiry: { method: "POST", body: ["subject", "message"], access: "guest" },
    },
  },
  supply: {
    title: "Supply",
    methods: {
      names: { method: "GET", id: "supply.catalog_v1", version: "v1", paged: true },
      catalog: { method: "GET", id: "supply.catalog_v2", version: "v2", paged: true },
    },
  },
};

// An application can name only the methods it calls. HTTP details come
// from describe/OpenAPI. Named example profiles additionally pin the
// business assumptions their screens rely on (e.g. approval is asynchronous).
export function profile(client) {
  if (record(client)) {
    const entries = Object.entries(client);
    const ids = new Set();
    requireContract(entries.length > 0, "operation selection");
    const methods = entries.map(([name, id]) => {
      requireContract(/^[A-Za-z][A-Za-z0-9_]*$/.test(name) &&
        !Object.hasOwn(Object.prototype, name) && name !== "then" &&
        typeof id === "string" && id.length > 0 && !ids.has(id), "operation selection");
      ids.add(id);
      return [name, { id, infer: true }];
    });
    return { title: "Nuages", methods: Object.fromEntries(methods) };
  }
  requireContract(typeof client === "string" && Object.hasOwn(clients, client), "client");
  return clients[client];
}

function requireContract(condition, name, title = "Nuages") {
  if (!condition) throw new Error(`Unsupported ${title} contract: ${name}`);
}

export const keyPattern = "^[1-9][0-9]*$";
export const amountPattern = "^(0|[1-9][0-9]*)$";
export const digitsPattern = "^[0-9]+$";
export const uuidPattern = "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";
export const nonBlankPattern = "[^\\s\\u0085]|\\uFEFF";
// Match the framework's condition as literal data. An arbitrary regular
// expression or branch from a server must never reach the browser validator.
const spaces = String.raw`\u0009-\u000D\u0020\u0085\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u3000`;
export const paddedPattern = "^[" + spaces + "]|[" + spaces + "]$";
export const maxKey = "9223372036854775807";

// Recognize the exact decimal overflow condition emitted by Nuages. This
// constructs a comparison string only. The client never compiles a pattern.
const overflow = [...maxKey].reduceRight((suffix, digit) => {
  const equal = suffix && digit + suffix;
  if (digit === "9") return equal;
  const greater = `[${Number(digit) + 1}-9]`;
  return equal ? `(?:${greater}|${equal})` : greater;
}, "");
const overflowRule = { minLength: maxKey.length, pattern: "^" + overflow, type: "string" };
const nulRule = { pattern: "\\u0000", type: "string" };

function exclusion({ type, anyOf, not, pattern, maxLength }, location) {
  const nullable = Array.isArray(type) && type.length === 2 && type.includes("string") && type.includes("null");
  const key = pattern === keyPattern;
  const expected = key ? overflowRule : nulRule;
  requireContract((type === "string" || nullable) && !anyOf &&
    (!key || maxLength === maxKey.length) && not?.type === "string" &&
    Object.keys(not).length === Object.keys(expected).length &&
    Object.entries(expected).every(([name, value]) => not[name] === value), location + ".not");
  return { ...expected };
}

function record(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

// A Rust callback has no browser equivalent. Keep the canonical constraints
// as inert, deterministic contract data so a change still invalidates an old
// client. In particular, never evaluate an app-supplied regular expression.
function canonicalText(source, nullable, location) {
  requireContract(record(source) && Object.keys(source).length > 0, location);
  const result = {};
  for (const key of Object.keys(source).sort()) {
    const value = source[key];
    const path = location + "." + key;
    switch (key) {
      case "minLength": case "maxLength":
        requireContract(Number.isSafeInteger(value) && value >= 0, path);
        break;
      case "pattern":
        requireContract(typeof value === "string", path);
        break;
      case "enum":
        requireContract(Array.isArray(value) && value.length > 0 &&
          value.every(item => typeof item === "string" || (nullable && item === null)), path);
        break;
      case "allOf":
        requireContract(Array.isArray(value) && value.length === 1 && record(value[0]) &&
          Object.keys(value[0]).length === 1 && value[0].pattern === nonBlankPattern, path);
        break;
      default: throw new Error("Unsupported normalized text constraint: " + path);
    }
    result[key] = value;
  }
  return result;
}

// Compile only shapes whose semantics the browser runtime implements. Keep
// the operation and nested location even for an unsupported item constraint.
function schema(source, location, input = false) {
  const check = (ok, key) => requireContract(ok, location + "." + key);
  requireContract(record(source), location);
  const result = {};
  const kinds = [source.type].flat();
  if (Object.hasOwn(source, "if") || Object.hasOwn(source, "else")) {
    const { if: condition, else: canonical, ...raw } = source;
    check(input && raw["x-trim"] === true && !raw["x-custom-normalization"] && kinds.includes("string") &&
      record(condition) && Object.keys(condition).length === 1 && condition.pattern === paddedPattern, "if");
    check(record(canonical) && Object.keys(canonical).length > 0 &&
      Object.keys(canonical).every(name => ["enum", "maxLength", "pattern"].includes(name)), "else");
    if (Object.hasOwn(canonical, "enum")) {
      check(Array.isArray(canonical.enum) &&
        canonical.enum.every(value => typeof value === "string" || (value === null && kinds.includes("null"))),
        "else.enum");
    }
    // Older generated clients already trim before a length check. Preserve
    // that descriptor when it is equivalent, including Agenda's forms.
    if (Object.keys(canonical).length === 1 && Object.hasOwn(canonical, "maxLength") &&
        !Object.hasOwn(raw, "maxLength") && !Object.hasOwn(raw, "enum") &&
        (raw.pattern === undefined || raw.pattern === nonBlankPattern)) {
      return schema({ ...raw, maxLength: canonical.maxLength }, location, input);
    }
    const contract = schema(raw, location, input);
    const rule = schema({ type: "string", ...canonical }, location + ".else", input);
    delete rule.type;
    contract.if = { pattern: paddedPattern };
    contract.else = rule;
    return contract;
  }
  for (const key of Object.keys(source).sort()) {
    const value = source[key];
    switch (key) {
      case "description": case "title": case "default":
        break;
      case "format":
        if (value === "uuid") {
          check(kinds.includes("string") && source.pattern === uuidPattern &&
            source.minLength === 36 && source.maxLength === 36, key);
          result.format = value;
        } else check(["uint32", "password"].includes(value), key);
        break;
      case "readOnly": case "writeOnly":
        check(typeof value === "boolean" && (!value || (key === "writeOnly") === input), key);
        break;
      case "type":
        check((kinds.length === 1 || (kinds.length === 2 && kinds.includes("null"))) &&
          new Set(kinds).size === kinds.length && kinds.every(t =>
            ["object", "array", "string", "boolean", "integer", "null"].includes(t)), key);
        result.type = value;
        break;
      case "properties":
        check(record(value) && kinds.includes("object"), key);
        result.properties = Object.fromEntries(Object.keys(value).sort().map(field => {
          const path = location + ".properties." + field;
          requireContract(/^[a-z][a-z0-9_]*$/.test(field), path);
          return [field, schema(value[field], path, input)];
        }));
        break;
      case "items":
        check(kinds.includes("array"), key);
        result.items = schema(value, location + ".items", input);
        break;
      case "anyOf":
        check(Array.isArray(value) && value.length > 0, key);
        result.anyOf = value.map((option, index) => schema(option, location + ".anyOf." + index, input));
        break;
      case "required":
        check(Array.isArray(value) && new Set(value).size === value.length &&
          value.every(name => typeof name === "string" && Object.hasOwn(source.properties ?? {}, name)), key);
        result.required = [...value].sort();
        break;
      case "not": result.not = exclusion(source, location); break;
      case "pattern":
        // Never compile a regular expression supplied by the server.
        check(kinds.includes("string") &&
          [keyPattern, amountPattern, digitsPattern, uuidPattern, nonBlankPattern].includes(value), key);
        result.pattern = value;
        break;
      case "x-empty-as-null":
        check(input && kinds.includes("string") && kinds.includes("null") && value === true, key);
        result[key] = value;
        break;
      case "x-trim": case "x-custom-normalization": case "x-custom-validation":
        check(input && kinds.includes("string") && value === true, key);
        result[key] = value;
        break;
      case "x-normalized-schema":
        check(input && kinds.includes("string") && source["x-custom-normalization"] === true, key);
        result[key] = canonicalText(value, kinds.includes("null"), location + "." + key);
        break;
      case "additionalProperties":
        check(kinds.includes("object") && typeof value === "boolean", key);
        result[key] = value;
        break;
      case "enum":
        check(Array.isArray(value) && value.length > 0 &&
          value.every(v => v === null || ["string", "boolean"].includes(typeof v) || Number.isSafeInteger(v)), key);
        result[key] = value;
        break;
      case "minItems": case "maxItems": case "maxProperties": case "minProperties":
      case "minimum": case "maximum": case "minLength": case "maxLength": {
        const type = key.endsWith("Items") ? "array" : key.endsWith("Properties") ? "object" :
          key.endsWith("Length") ? "string" : "integer";
        check(kinds.includes(type) && Number.isSafeInteger(value) && (type === "integer" || value >= 0), key);
        result[key] = value;
        break;
      }
      default: throw new Error("Unsupported Nuages schema keyword: " + location + "." + key);
    }
  }
  if (result.anyOf) check(Object.keys(result).length === 1, "anyOf");
  else check(result.type, "type");
  if (kinds.includes("array")) check(result.items, "items");
  if (kinds.includes("object")) check(result.properties, "properties");
  return result;
}

function midnight(day) {
  requireContract(typeof day === "string" && /^\d{4}-\d{2}-\d{2}$/.test(day), "lifecycle date");
  const date = new Date(day + "T00:00:00Z");
  requireContract(!Number.isNaN(date.valueOf()) && date.toISOString().startsWith(day), "lifecycle date");
  return date;
}

// These three response headers travel together with the OpenAPI operation.
// An announced end date is informational. Only the server can retire a route.
function lifecycle(source, definition, contract, ok) {
  const headers = {};
  const version = source["x-api-version"];
  if (definition.version) ok(version === definition.version);
  if (version !== undefined) {
    ok(typeof version === "string" && /^[A-Za-z0-9._-]+$/.test(version));
    headers["API-Version"] = version;
  }
  const since = source["x-deprecated-since"];
  const until = source["x-sunset"];
  if (source.deprecated === true) {
    const start = midnight(since);
    const end = midnight(until);
    ok(start < end);
    headers.Deprecation = "@" + start.valueOf() / 1000;
    headers.Sunset = end.toUTCString();
  } else {
    ok((source.deprecated === false || source.deprecated === undefined) &&
      since === undefined && until === undefined);
  }
  if (Object.keys(headers).length) contract.headers = headers;
}

function inferred(method, path, op, id) {
  const ok = (condition, field) => requireContract(condition, id + "." + field);
  ok(["GET", "POST", "PATCH", "PUT", "DELETE"].includes(method), "method");
  ok(record(op.responses), "responses");
  const has = status => Object.hasOwn(op.responses, status);
  const conditional = has(304);
  const extra = [201, 202].filter(has);
  ok(!conditional || method === "GET", "responses.304");
  ok(extra.length === 0 || (method === "POST" && extra.length === 1), "responses");
  const primary = has(200) ? "200" : (extra.length ? String(extra[0]) : "204");
  ok(!has(204) || (!conditional && !has(202) && !(has(200) && has(201)) &&
    (primary === "204" || method !== "GET")), "responses.204");
  ok(!op.requestBody || !["GET", "DELETE"].includes(method), "requestBody");
  const guest = op["x-guest"] === true;
  const anonymous = Array.isArray(op.security) && op.security.some(rule => record(rule) && !Object.keys(rule).length);
  ok(!guest || method === "POST", "security");
  return {
    id, method, key: path.includes("{id}"), org: path.includes("{org}"),
    access: guest ? "guest" : (anonymous ? "public" : "session"),
    body: op.requestBody ? [] : undefined,
    success: primary, emptyWhenHidden: has(204) && primary !== "204",
    conditional, additionalSuccess: has(200) && extra.length ? String(extra[0]) : undefined,
  };
}

function operation(name, method, path, source, definition, title) {
  const custom = definition.infer === true;
  if (custom) definition = inferred(method, path, source, definition.id);
  const write = method !== "GET";
  const { key = false, org = false, body, access } = definition;
  const id = definition.id ?? name;
  const ok = (condition, reason = "") =>
    requireContract(condition, id + (reason ? "." + reason : ""), title);

  // Literal same-origin segments only. A custom handler may have a child
  // collection after its single id. Named profiles still require a final id.
  const segments = path.split("/");
  ok(segments.shift() === "" && segments.pop() === "" && segments.length > 0, "path");
  if (key) {
    const at = segments.indexOf("{id}");
    ok(at > 0 && (custom || at === segments.length - 1) &&
      (!org || segments.indexOf("{org}") < at), "path.id");
    segments.splice(at, 1);
  }
  if (org) {
    const at = segments.indexOf("{org}");
    ok(at > 0 && at < segments.length - 1, "path.org");
    segments.splice(at, 1);
  }
  ok(segments.length > 0 && segments.every(part => /^[A-Za-z0-9_-]+$/.test(part)), "path");
  ok(method === definition.method, "method");
  const security = source.security;
  ok(!Object.hasOwn(source, "x-webhook") && (access === "guest"
    ? source["x-guest"] === true : !Object.hasOwn(source, "x-guest")), "security");
  ok(Array.isArray(security) && security.every(record) &&
    security.some(rule => Array.isArray(rule.session)) &&
    security.every(rule => Object.keys(rule).length === 0
      ? !write && access !== "session"
      : Object.keys(rule).length === 1 && Array.isArray(rule.session) && !rule.session.length), "security");
  if (definition.version || access === "public") ok(security.some(rule => !Object.keys(rule).length), "security");

  // An id in the query belongs to the query object, including on a path
  // that also has a positional id. Reject duplicates within each location.
  const params = new Map();
  const pathParams = custom ? new Map() : params;
  ok(Array.isArray(source.parameters), "parameters");
  for (const param of source.parameters) {
    const bucket = param?.in === "path" ? pathParams : params;
    ok(typeof param?.name === "string" && /^[a-zA-Z][a-zA-Z0-9_-]*$/.test(param.name) &&
      !bucket.has(param.name), "parameters");
    bucket.set(param.name, param);
  }
  for (const header of ["X-CSRF-Token", "Origin"]) {
    const param = params.get(header);
    ok(write
      ? param?.in === "header" && param.required === true && param.schema?.type === "string"
      : !param, "parameters." + header);
    params.delete(header);
  }
  const contract = { method, path };
  if (access) contract.access = access;
  if (definition.additionalSuccess || definition.conditional) contract.withStatus = true;
  if (definition.conditional) {
    const param = params.get("If-None-Match");
    ok(!write && param?.in === "header" && param.required === false &&
      param.schema?.type === "string" && Object.keys(param.schema).length === 1,
      "parameters.If-None-Match");
    params.delete("If-None-Match");
    contract.conditional = true;
  }
  lifecycle(source, definition, contract, ok);
  for (const property of [...(org ? ["org"] : []), ...(key ? ["id"] : [])]) {
    const param = pathParams.get(property);
    const where = "parameters." + property;
    ok(param?.in === "path" && param.required === true && param.schema?.type === "string" &&
      param.schema.pattern === keyPattern, where);
    contract[property] = schema(param.schema, id + "." + where, true);
    pathParams.delete(property);
  }
  if (custom) ok(pathParams.size === 0, "parameters.path");
  if (definition.paged) ok(params.get("page")?.schema?.type === "integer", "parameters.page");
  const requiredQuery = [];
  const scalar = type => ["string", "integer", "boolean"].includes(type);
  contract.query = Object.fromEntries([...params.keys()].sort().map(field => {
    const param = params.get(field);
    const where = "parameters." + field;
    ok(param.in === "query" && (param.required === false || (custom && param.required === true)), where);
    if (param.required) requiredQuery.push(field);
    const rule = schema(param.schema, id + "." + where, true);
    if (custom) {
      ok((param.style === undefined || param.style === "form") &&
        (param.explode === undefined || param.explode === true) &&
        !param.allowReserved && !param.content, where);
    }
    if (custom && rule.type === "array") {
      ok(param.style === "form" && param.explode === true && rule.minItems === 1 &&
        (rule.maxItems === undefined || rule.maxItems >= 1) && scalar(rule.items.type), where);
    } else {
      ok(scalar(rule.type), where);
    }
    return [field, rule];
  }));
  if (requiredQuery.length) contract.requiredQuery = requiredQuery;
  if (body) {
    ok(source.requestBody?.required === true && record(source.requestBody.content) &&
      Object.keys(source.requestBody.content).length === 1, "requestBody");
    contract.body = schema(source.requestBody.content["application/json"]?.schema, id + ".requestBody", true);
    ok(contract.body.type === "object" && contract.body.additionalProperties === false, "requestBody");
    for (const field of body) ok(contract.body.required?.includes(field), "requestBody." + field);
  } else {
    ok(!source.requestBody, "requestBody");
  }
  ok(record(source.responses), "responses");
  contract.responses = {};
  for (const [status, reply] of Object.entries(source.responses)) {
    const where = "responses." + status;
    ok(record(reply), where);
    for (const [header, value] of Object.entries(contract.headers ?? {})) {
      const field = reply.headers?.[header];
      ok(field?.required === true && field.schema?.type === "string" && field.schema.const === value, where + "." + header);
    }
    if (definition.conditional && (status === "200" || status === "304")) {
      const etag = reply.headers?.ETag;
      ok(etag?.required === true && etag.schema?.type === "string" &&
        Object.keys(etag.schema).length === 1, where + ".ETag");
    }
    if (status === "200" || status === definition.additionalSuccess ||
        (status !== "204" && status === definition.success)) {
      ok(definition.success !== "204", where);
      contract.responses[status] = schema(reply.content?.["application/json"]?.schema, id + "." + where);
    } else if (status === "304" && definition.conditional) {
      ok(!Object.hasOwn(reply, "content"), where);
      contract.responses[status] = null;
    } else if (status === "204") {
      ok(!reply.content && (definition.success === "204" || definition.emptyWhenHidden), where);
      contract.responses[status] = null;
    } else {
      ok(/^[45]\d\d$/.test(status), where);
      // Nuages expands shared errors when attaching lifecycle headers.
      ok(contract.headers
        ? reply.content?.["application/problem+json"]?.schema?.$ref === "#/components/schemas/Problem"
        : /^#\/components\/responses\/(Problem|Unauthorized|RateLimited)$/.test(reply.$ref), where);
    }
  }
  ok(Object.hasOwn(contract.responses, definition.success ?? "200"), "responses");
  const extra = definition.conditional ? "304" : definition.additionalSuccess;
  if (extra) ok(Object.hasOwn(contract.responses, extra), "responses." + extra);
  if (definition.conflict) ok(source.responses["409"], "responses.409");
  return contract;
}

export function select(document, client = "board") {
  const { methods, title } = profile(client);
  const selected = new Map(Object.entries(methods).map(([name, definition]) =>
    [definition.id ?? name, [name, definition]]));
  requireContract(typeof document?.openapi === "string" && document.openapi.startsWith("3.1.") &&
    record(document.paths), "OpenAPI 3.1");
  const scheme = document.components?.securitySchemes?.session;
  requireContract(scheme?.type === "apiKey" && scheme.in === "cookie", "session cookie");
  const contracts = new Map();
  for (const [path, item] of Object.entries(document.paths)) {
    requireContract(record(item), "paths." + path);
    for (const [method, source] of Object.entries(item)) {
      const entry = selected.get(source?.operationId);
      if (!entry) continue;
      const [name, definition] = entry;
      requireContract(!contracts.has(name) && !item.parameters, name);
      contracts.set(name, operation(name, method.toUpperCase(), path, source, definition, title));
    }
  }
  return Object.fromEntries(Object.keys(methods).map(name => {
    if (!contracts.has(name)) throw new Error(`Missing operation: ${name}`);
    return [name, contracts.get(name)];
  }));
}
