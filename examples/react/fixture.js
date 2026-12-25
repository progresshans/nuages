// Exercise a relocated service without keeping a second copy of Board's
// schema. The independent drift check consumes the real `board describe`.
import { operations } from "./board.generated.js";

export function schema() {
  const paths = {};
  for (const [operationId, contract] of Object.entries(operations)) {
    const path = contract.path.replace(/^\/api\/(auth\/)?/, "/v1/").replace("/articles/", "/posts/");
    const write = contract.method !== "GET";
    const parameters = Object.entries(contract.query).map(([name, schema]) =>
      ({ name, schema, in: "query", required: false }));
    if (contract.id) parameters.push({ name: "id", in: "path", required: true, schema: contract.id });
    if (write) {
      for (const name of ["X-CSRF-Token", "Origin"]) {
        parameters.push({ name, in: "header", required: true, schema: { type: "string" } });
      }
    }
    const responses = { 409: { $ref: "#/components/responses/Problem" } };
    for (const [status, shape] of Object.entries(contract.responses)) {
      responses[status] = shape ? json(shape) : { description: "No content" };
    }
    const operation = {
      operationId, parameters, responses, security: write ? [{ session: [] }] : [{}, { session: [] }],
    };
    if (contract.body) operation.requestBody = { required: true, ...json(contract.body) };
    (paths[path] ??= {})[contract.method.toLowerCase()] = operation;
  }
  return structuredClone({
    openapi: "3.1.1", paths,
    components: { securitySchemes: { session: { type: "apiKey", in: "cookie", name: "nuages" } } },
  });
}

function json(schema) {
  return { content: { "application/json": { schema } } };
}
