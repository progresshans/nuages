import assert from "node:assert/strict";
import test from "node:test";
import { connect } from "./api.js";
import { schema } from "./fixture.js";
import { generate } from "./generate.js";

test("emit executable operation methods and constraints for a changed Board deployment", async () => {
  const document = schema();
  const patch = document.paths["/v1/posts/{id}/"].patch;
  patch.requestBody.content["application/json"].schema.properties.title.maxLength = 40;
  const source = generate(document);
  document.paths = Object.fromEntries(Object.entries(document.paths).reverse());
  patch.parameters.reverse();
  assert.equal(generate(document), source);
  const generated = await import("data:text/javascript;charset=utf-8," + encodeURIComponent(source));
  const client = generated.board((name, inputs) => ({ operation: generated.operations[name], inputs }));
  const body = { title: "Edited", version: 5 };
  const { operation, inputs } = client.articles_update("17", body);
  assert.equal(operation.path, "/v1/posts/{id}/");
  assert.equal(operation.method, "PATCH");
  assert.equal(operation.body.properties.title.maxLength, 40);
  assert.deepEqual(inputs, { id: "17", body, query: {} });
  assert.deepEqual(client.articles_list({ page: 2 }).inputs.query, { page: 2 });
  await assert.rejects(connect(() => Response.json(document)), /Regenerate/);
});

test("unsafe or unsupported operation contracts fail before dispatch", async () => {
  for (const alter of [
    doc => { delete doc.paths["/v1/login/"]; },
    doc => { doc.paths["/v1/second/"] = doc.paths["/v1/login/"]; },
    doc => { doc.components.securitySchemes.session.in = "query"; },
    doc => { doc.paths["/v1/login/"].post.security = [{}]; },
    doc => { doc.paths["/v1/login/"].post.parameters.pop(); },
    doc => { doc.paths["/v1/login/"].post.parameters[1].required = false; },
    doc => { doc.paths["/v1/posts/{id}/"].patch.parameters[1].schema.pattern = ".*"; },
    doc => { doc.paths["/v1/posts/{id}/"].patch.requestBody.content["application/json"].schema.required = []; },
    doc => { doc.paths["/v1/login/"].post.requestBody.content["application/json"].schema.not = {}; },
    ...["//other.test/login/", "/bad/../login/", "/bad/%2e%2e/login/", "/bad\\login/", "/login/?next=a"]
      .map(path => doc => { doc.paths[path] = doc.paths["/v1/login/"]; delete doc.paths["/v1/login/"]; }),
  ]) {
    const document = schema();
    alter(document);
    assert.throws(() => generate(document));
    const calls = [];
    await assert.rejects(connect(url => { calls.push(url); return Response.json(document); }));
    assert.deepEqual(calls, ["/openapi.json"]);
  }
});
