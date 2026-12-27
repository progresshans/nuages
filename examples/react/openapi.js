// Only these app-owned aliases become JavaScript identifiers. A server can
// describe a new URL or shape, never add an operation to the application.
const clients = {
  board: {
    title: "Board",
    methods: {
      session: { method: "GET" },
      login: { method: "POST", body: ["username", "password"] },
      logout: { method: "POST", success: "204" },
      articles_list: { method: "GET", paged: true },
      articles_detail: { method: "GET", key: true },
      articles_update: { method: "PATCH", key: true, body: ["version"], conflict: true },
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

export function profile(client) {
  requireContract(typeof client === "string" && Object.hasOwn(clients, client), "client");
  return clients[client];
}

function requireContract(condition, name, title = "Nuages") {
  if (!condition) throw new Error(`Unsupported ${title} contract: ${name}`);
}

const keyPattern = "^[1-9][0-9]*$";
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

function exclusion({ type, anyOf, not, pattern, maxLength }) {
  const nullable = Array.isArray(type) && type.length === 2 && type.includes("string") && type.includes("null");
  requireContract((type === "string" || nullable) && !anyOf, "string exclusion");
  const key = pattern === keyPattern;
  const expected = key ? overflowRule : nulRule;
  requireContract((!key || maxLength === maxKey.length) && not?.type === "string" &&
    Object.keys(not).length === Object.keys(expected).length &&
    Object.entries(expected).every(([name, value]) => not[name] === value), "string exclusion");
  return { ...expected };
}

// A deliberately narrow subset of the schemas produced by Nuages. Refuse
// unknown constraints rather than generate a client that silently ignores them.
function schema(source) {
  const result = {};
  for (const key of Object.keys(source).sort()) {
    const value = source[key];
    switch (key) {
      case "description": case "title": case "default": case "format":
      case "readOnly": case "writeOnly":
        break;
      case "type":
        requireContract([value].flat().every(t =>
          ["object", "array", "string", "boolean", "integer", "null"].includes(t)), "type");
        result.type = value;
        break;
      case "properties":
        result.properties = Object.fromEntries(Object.keys(value).sort().map(field => {
          requireContract(/^[a-z][a-z0-9_]*$/.test(field), "field");
          return [field, schema(value[field])];
        }));
        break;
      case "items": result.items = schema(value); break;
      case "anyOf": result.anyOf = value.map(schema); break;
      case "required": result.required = [...value].sort(); break;
      case "not": result.not = exclusion(source); break;
      case "pattern":
        // Do not run arbitrary regular expressions supplied by an API host.
        requireContract(value === keyPattern, "key pattern");
        result.pattern = value;
        break;
      case "minItems": case "maxItems": case "maxProperties":
      case "additionalProperties": case "minProperties": case "enum":
      case "minimum": case "maximum": case "minLength": case "maxLength":
        result[key] = value;
        break;
      default: throw new Error(`Unsupported Nuages schema keyword: ${key}`);
    }
  }
  requireContract(result.type || result.anyOf, "schema");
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

function operation(name, method, path, source, definition, title) {
  const write = method !== "GET";
  const { key = false, body } = definition;
  const ok = condition => requireContract(condition, name, title);
  // Only literal local segments and the declared whole {id} segment are used.
  // Encoded traversal, authority prefixes, queries and fragments are rejected.
  ok(/^\/(?:[A-Za-z0-9_-]+\/)+(?:\{id\}\/)?$/.test(path));
  ok(key === path.includes("{id}"));
  ok(method === definition.method);
  const security = source.security;
  ok(security?.some(rule => Array.isArray(rule.session)));
  ok(security.every(rule => Object.keys(rule).length === 0
    ? !write
    : Object.keys(rule).length === 1 && Array.isArray(rule.session) && !rule.session.length));

  if (definition.version) ok(security.some(rule => !Object.keys(rule).length));
  const params = new Map();
  for (const param of source.parameters) {
    ok(/^[a-zA-Z][a-zA-Z0-9_-]*$/.test(param.name) && !params.has(param.name));
    params.set(param.name, param);
  }
  for (const header of ["X-CSRF-Token", "Origin"]) {
    const param = params.get(header);
    ok(write
      ? param?.in === "header" && param.required && param.schema.type === "string"
      : !param);
    params.delete(header);
  }
  const contract = { method, path };
  lifecycle(source, definition, contract, ok);
  if (key) {
    const id = params.get("id");
    ok(id?.in === "path" && id.required && id.schema.type === "string");
    contract.id = schema(id.schema);
    params.delete("id");
  }
  if (definition.paged) ok(params.get("page")?.schema.type === "integer");
  contract.query = Object.fromEntries([...params.keys()].sort().map(field => {
    const param = params.get(field);
    ok(param.in === "query" && !param.required);
    return [field, schema(param.schema)];
  }));
  if (body) {
    ok(source.requestBody?.required);
    contract.body = schema(source.requestBody.content["application/json"].schema);
    ok(contract.body.type === "object" && contract.body.additionalProperties === false);
    ok(body.every(field => contract.body.required?.includes(field)));
  } else {
    ok(!source.requestBody);
  }
  contract.responses = {};
  for (const [status, reply] of Object.entries(source.responses)) {
    for (const [header, value] of Object.entries(contract.headers ?? {})) {
      const field = reply.headers?.[header];
      ok(field?.required === true && field.schema?.type === "string" && field.schema.const === value);
    }
    if (status === "200") contract.responses[status] = schema(reply.content["application/json"].schema);
    else if (status === "204") {
      ok(!reply.content);
      contract.responses[status] = null;
    } else {
      ok(/^[45]\d\d$/.test(status));
      // Nuages expands shared errors when attaching lifecycle headers.
      ok(contract.headers
        ? reply.content?.["application/problem+json"]?.schema?.$ref === "#/components/schemas/Problem"
        : /^#\/components\/responses\/(Problem|Unauthorized|RateLimited)$/.test(reply.$ref));
    }
  }
  ok(Object.hasOwn(contract.responses, definition.success ?? "200"));
  if (definition.conflict) ok(source.responses["409"]);
  return contract;
}

export function select(document, client = "board") {
  const { methods, title } = profile(client);
  const selected = new Map(Object.entries(methods).map(([name, definition]) =>
    [definition.id ?? name, [name, definition]]));
  const scheme = document.components?.securitySchemes?.session;
  requireContract(document.openapi?.startsWith("3.1."), "OpenAPI 3.1");
  requireContract(scheme?.type === "apiKey" && scheme.in === "cookie", "session cookie");
  const contracts = new Map();
  for (const [path, item] of Object.entries(document.paths)) {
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
