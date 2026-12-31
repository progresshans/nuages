import { operations } from "./board.generated.js";
import { profile } from "./openapi.js";

// Rebuild the selected subset for browser tests using the real generated
// descriptors. Check generation drift separately with each app's describe.
export function clientSchema(client, operations, relocate = path => path) {
  const paths = {};
  const { methods } = profile(client);
  for (const [name, contract] of Object.entries(operations)) {
    const path = relocate(contract.path);
    const write = contract.method !== "GET";
    const parameters = Object.entries(contract.query).map(([name, schema]) => ({
      name, schema, in: "query", required: contract.requiredQuery?.includes(name) ?? false,
      ...(schema.type === "array" ? { style: "form", explode: true } : {}),
    }));
    for (const key of ["org", "id"]) {
      if (contract[key]) parameters.push({ name: key, in: "path", required: true, schema: contract[key] });
    }
    if (write) {
      for (const name of ["X-CSRF-Token", "Origin"]) {
        parameters.push({ name, in: "header", required: true, schema: { type: "string" } });
      }
    }
    if (contract.conditional) {
      parameters.push({ name: "If-None-Match", in: "header", required: false, schema: { type: "string" } });
    }
    const responses = { 409: { $ref: "#/components/responses/Problem" } };
    for (const [status, shape] of Object.entries(contract.responses)) {
      responses[status] = shape ? json(shape) : { description: "No content" };
      if (contract.conditional) {
        responses[status].headers = { ETag: { required: true, schema: { type: "string" } } };
      }
    }
    const operation = {
      operationId: methods[name].id ?? name, parameters, responses,
      security: write || contract.access === "session" ? [{ session: [] }] : [{}, { session: [] }],
    };
    if (contract.access === "guest") operation["x-guest"] = true;
    if (contract.body) operation.requestBody = { required: true, ...json(contract.body) };
    if (contract.headers) {
      operation["x-api-version"] = contract.headers["API-Version"];
      responses[409] = { content: { "application/problem+json": { schema: { $ref: "#/components/schemas/Problem" } } } };
      for (const reply of Object.values(responses)) {
        reply.headers = Object.fromEntries(Object.entries(contract.headers).map(([key, value]) =>
          [key, { required: true, schema: { type: "string", const: value } }]));
      }
    }
    (paths[path] ??= {})[contract.method.toLowerCase()] = operation;
  }
  // Match a real describe response: shared generated schema objects become
  // independent JSON values at each location in the document.
  return JSON.parse(JSON.stringify({
    openapi: "3.1.1", paths,
    components: { securitySchemes: { session: { type: "apiKey", in: "cookie", name: "nuages" } } },
  }));
}

// Verify relocated Board paths without keeping a second copy of the schema.
export function schema() {
  return clientSchema("board", operations, path =>
    path.replace(/^\/api\/(auth\/)?/, "/v1/").replace("/articles/", "/posts/"));
}

function json(schema) {
  return { content: { "application/json": { schema } } };
}
