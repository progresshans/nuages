// The application selects operations by role. Everything sent over the wire,
// including URL templates, parameter rules and body shapes, comes from Board.
const selected = {
  session: "GET",
  login: "POST",
  logout: "POST",
  articles_list: "GET",
  articles_detail: "GET",
  articles_update: "PATCH",
};

function requireContract(condition, name) {
  if (!condition) throw new Error(`Unsupported Board contract: ${name}`);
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
      case "pattern":
        // Do not run arbitrary regular expressions supplied by an API host.
        requireContract(value === "^[1-9][0-9]*$", "key pattern");
        result.pattern = value;
        break;
      case "additionalProperties": case "minProperties": case "enum":
      case "minimum": case "maximum": case "minLength": case "maxLength":
        result[key] = value;
        break;
      default: throw new Error(`Unsupported Board schema keyword: ${key}`);
    }
  }
  requireContract(result.type || result.anyOf, "schema");
  return result;
}

function operation(name, method, path, source) {
  const write = method !== "GET";
  const key = name === "articles_detail" || name === "articles_update";
  const body = name === "login" || name === "articles_update";
  const ok = condition => requireContract(condition, name);
  // Only literal local segments and the declared whole {id} segment are used.
  // Encoded traversal, authority prefixes, queries and fragments are rejected.
  ok(/^\/(?:[A-Za-z0-9_-]+\/)+(?:\{id\}\/)?$/.test(path));
  ok(key === path.includes("{id}"));
  ok(method === selected[name]);
  const security = source.security;
  ok(security?.some(rule => Array.isArray(rule.session)));
  ok(security.every(rule => Object.keys(rule).length === 0
    ? !write
    : Object.keys(rule).length === 1 && Array.isArray(rule.session) && !rule.session.length));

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
  if (key) {
    const id = params.get("id");
    ok(id?.in === "path" && id.required && id.schema.type === "string");
    contract.id = schema(id.schema);
    params.delete("id");
  }
  if (name === "articles_list") ok(params.get("page")?.schema.type === "integer");
  contract.query = Object.fromEntries([...params.keys()].sort().map(field => {
    const param = params.get(field);
    ok(param.in === "query" && !param.required);
    return [field, schema(param.schema)];
  }));
  if (body) {
    ok(source.requestBody?.required);
    contract.body = schema(source.requestBody.content["application/json"].schema);
    ok(contract.body.type === "object" && contract.body.additionalProperties === false);
    const fields = name === "login" ? ["username", "password"] : ["version"];
    ok(fields.every(field => contract.body.required?.includes(field)));
  } else {
    ok(!source.requestBody);
  }
  contract.responses = {};
  for (const [status, reply] of Object.entries(source.responses)) {
    if (status === "200") contract.responses[status] = schema(reply.content["application/json"].schema);
    else if (status === "204") {
      ok(!reply.content);
      contract.responses[status] = null;
    } else {
      ok(/^[45]\d\d$/.test(status) && /^#\/components\/responses\/(Problem|Unauthorized|RateLimited)$/.test(reply.$ref));
    }
  }
  ok(Object.hasOwn(contract.responses, name === "logout" ? "204" : "200"));
  if (name === "articles_update") ok(source.responses["409"]);
  return contract;
}

export function select(document) {
  const scheme = document.components?.securitySchemes?.session;
  requireContract(document.openapi?.startsWith("3.1."), "OpenAPI 3.1");
  requireContract(scheme?.type === "apiKey" && scheme.in === "cookie", "session cookie");
  const contracts = new Map();
  for (const [path, item] of Object.entries(document.paths)) {
    for (const [method, source] of Object.entries(item)) {
      const name = source?.operationId;
      if (!Object.hasOwn(selected, name)) continue;
      requireContract(!contracts.has(name) && !item.parameters, name);
      contracts.set(name, operation(name, method.toUpperCase(), path, source));
    }
  }
  return Object.fromEntries(Object.keys(selected).map(name => {
    if (!contracts.has(name)) throw new Error(`Missing operation: ${name}`);
    return [name, contracts.get(name)];
  }));
}
