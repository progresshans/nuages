// Generate declarations from the same normalized operations as the JS runtime.
// OpenAPI text is data. Only app-owned client names become TS identifiers.
function literal(value) {
  return JSON.stringify(value).replaceAll("\u2028", "\\u2028").replaceAll("\u2029", "\\u2029");
}

function fail(path, reason) {
  throw new Error(`Unsupported Nuages schema at ${path}: ${reason}`);
}

const union = types => [...new Set(types)].join(" | ");

// Name identical object types once, including the same order returned for
// 200 (replay) and 201 (new). Nullability and omission are independent.
function shapes() {
  const entries = new Map();
  const helpers = new Set();

  function object(rule, path) {
    const properties = rule.properties;
    if (!properties || typeof properties !== "object" || Array.isArray(properties)) {
      fail(path, "expected object properties");
    }
    const required = new Set(rule.required ?? []);
    for (const name of required) {
      if (!Object.hasOwn(properties, name)) fail(path, `unknown required field ${literal(name)}`);
    }
    const mandatory = [];
    const optional = [];
    for (const name of Object.keys(properties).sort()) {
      const type = render(properties[name], `${path}.properties.${name}`);
      if (required.has(name)) mandatory.push(`  ${literal(name)}: ${type};`);
      else optional.push(`  ${literal(name)}?: ${type};`);
    }
    if (!mandatory.length && !optional.length) {
      return rule.additionalProperties === false ? "Record<string, never>" : "Record<string, unknown>";
    }
    // A PATCH requires the revision and at least one actual change.
    let description;
    if (optional.length && rule.minProperties === mandatory.length + 1 && rule.additionalProperties === false) {
      helpers.add("type AtLeastOne<T> = { [P in keyof T]-?: Required<Pick<T, P>> & Omit<T, P> }[keyof T];");
      description = (mandatory.length ? `{\n${mandatory.join("\n")}\n} & ` : "") +
        `AtLeastOne<{\n${optional.join("\n")}\n}>`;
    } else {
      description = `{\n${[...mandatory, ...optional].join("\n")}\n}`;
    }
    if (!entries.has(description)) entries.set(description, `Shape${entries.size + 1}`);
    return entries.get(description);
  }

  function render(rule, path) {
    if (!rule || typeof rule !== "object") fail(path, "missing type");
    if (rule.enum) {
      if (!Array.isArray(rule.enum) || !rule.enum.length) fail(path, "expected literal enum values");
      return union(rule.enum.map((value, index) => {
        const kind = value === null ? "null" : Number.isSafeInteger(value) ? "integer" : typeof value;
        if (!["null", "integer", "string", "boolean"].includes(kind) || ![rule.type].flat().includes(kind)) {
          fail(path + ".enum[" + index + "]", "literal does not match the field type");
        }
        return literal(value);
      }));
    }
    if (rule.anyOf) {
      if (!Array.isArray(rule.anyOf) || !rule.anyOf.length) fail(path, "empty anyOf");
      return union(rule.anyOf.map((option, i) => render(option, `${path}.anyOf[${i}]`)));
    }
    const types = Array.isArray(rule.type) ? rule.type : [rule.type];
    if (!types.length) fail(path, "empty type");
    return union(types.map(type => {
      switch (type) {
        case "boolean": case "string": case "null": return type;
        case "integer": return "number";
        case "object": return object(rule, path);
        case "array": {
          const item = render(rule.items, `${path}.items`);
          if (rule.minItems === 1) {
            helpers.add("type NonEmpty<T> = [T, ...T[]];");
            return `NonEmpty<${item}>`;
          }
          return `Array<${item}>`;
        }
        default: fail(path, `unsupported type ${type}`);
      }
    }));
  }

  return {
    render,
    declarations: () => [...helpers, ...[...entries].map(([type, name]) => `type ${name} = ${type};`)],
  };
}

export function declarations(document, client, profile, operations) {
  const types = shapes();
  const definitions = [];
  const methods = [];
  const descriptors = [];
  const conditional = [];

  for (const [name, operation] of Object.entries(operations)) {
    const key = literal(name);
    // The selector already established uniqueness. Read documented errors
    // from this operation only, without adding metadata to the runtime JS.
    const id = profile.methods[name].id ?? name;
    const op = Object.values(document.paths[operation.path]).find(op => op?.operationId === id);
    const location = `${id} (${operation.method} ${operation.path})`;
    const access = operation.access ?? (op.security.some(rule => !Object.keys(rule).length) ? "public" : "session");
    const errors = Object.keys(op.responses).filter(code => /^[45]\d\d$/.test(code)).sort();
    const path = [];
    const args = [];
    for (const field of ["org", "id"]) {
      if (!Object.hasOwn(operation, field)) continue;
      path.push(`${field}: ${types.render(operation[field], `${location}.path.${field}`)}`);
      args.push(`${field}: Path<${key}>["${field}"]`);
    }
    const query = types.render({
      type: "object", properties: operation.query, required: operation.requiredQuery, additionalProperties: false,
    }, `${location}.query`);
    const input = operation.body ? types.render(operation.body, `${location}.requestBody`) : "never";
    if (operation.body) args.push(`body: Input<${key}>`);
    args.push(`query${operation.requiredQuery ? "" : "?"}: Query<${key}>`);
    if (operation.conditional) {
      conditional.push(key);
      args.push(`headers?: RequestHeaders<${key}>`);
    }
    const responses = Object.entries(operation.responses).map(([status, schema]) =>
      `${status}: ${schema ? types.render(schema, `${location}.responses.${status}`) : "undefined"}`);
    definitions.push(
      `  ${key}: {`,
      `    access: ${literal(access)};`,
      `    path: ${path.length ? `{ ${path.join("; ")} }` : "never"};`,
      `    query: ${query};`,
      `    input: ${input};`,
      `    responses: { ${responses.join("; ")} };`,
      `    withStatus: ${operation.withStatus === true};`,
      `    errors: ${errors.join(" | ") || "never"};`,
      "  };",
    );
    const auth = operation.access ? ` & { readonly access: ${literal(access)} }` : "";
    const status = operation.withStatus ? " & { readonly withStatus: true }" : "";
    const revalidate = operation.conditional ? " & { readonly conditional: true }" : "";
    descriptors.push(`  readonly ${key}: Descriptor<${literal(operation.method)}, ${literal(operation.path)}, keyof Responses<${key}>>${auth}${status}${revalidate};`);
    methods.push(`  ${key}(${args.join(", ")}): Promise<Output<${key}>>;`);
  }

  return [
    `// Generated by generate.js from ${profile.title} OpenAPI 3.1. Do not edit by hand.`,
    'import type { Descriptor, Problem } from "./wire.js";',
    "",
    ...types.declarations(),
    "",
    "interface Definitions {",
    ...definitions,
    "}",
    "",
    "export type Operation = keyof Definitions;",
    'export type Access<K extends Operation> = Definitions[K]["access"];',
    'export type Path<K extends Operation> = Definitions[K]["path"];',
    'export type Query<K extends Operation> = Definitions[K]["query"];',
    'export type Input<K extends Operation> = Definitions[K]["input"];',
    'export type Responses<K extends Operation> = Definitions[K]["responses"];',
    ...(conditional.length ? [
      `type Conditional = ${union(conditional)};`,
      'export type RequestHeaders<K extends Operation> = K extends Conditional ? { "If-None-Match"?: string } : never;',
      'export type ResponseHeaders<K extends Operation> = K extends Conditional ? { ETag: string } : never;',
    ] : []),
    'export type Output<K extends Operation> = K extends Operation ? Definitions[K]["withStatus"] extends true',
    '  ? { [S in keyof Responses<K>]: { status: S; body: Responses<K>[S] }' +
      (conditional.length ? ' & (K extends Conditional ? { headers: ResponseHeaders<K> } : {})' : '') +
      ' }[keyof Responses<K>]',
    '  : Responses<K>[keyof Responses<K>] : never;',
    'export type Failure<K extends Operation, S extends number = number> =',
    '  [Extract<Definitions[K]["errors"], S>] extends [never] ? never : Problem<Extract<Definitions[K]["errors"], S>>;',
    "export type Conflict<K extends Operation> = Failure<K, 409>;",
    "export type PermissionDenied<K extends Operation> = Failure<K, 403>;",
    "",
    "export type Request<K extends Operation> = { query: Query<K> }",
    "  & ([Path<K>] extends [never] ? {} : Path<K>)",
    ...(conditional.length ? ["  & (K extends Conditional ? { headers: RequestHeaders<K> } : {})"] : []),
    "  & ([Input<K>] extends [never] ? {} : { body: Input<K> });",
    "export type Call = <K extends Operation>(name: K, request: Request<K>) => Promise<Output<K>>;",
    "",
    `export interface ${profile.title}Client {`,
    ...methods,
    "}",
    "export const operations: {",
    ...descriptors,
    "};",
    `export function ${client}(call: Call): ${profile.title}Client;`,
    "",
  ].join("\n");
}
