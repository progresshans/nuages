// Compile without emitting JS. Each rejected example must keep producing a
// diagnostic or TypeScript reports an unused @ts-expect-error directive.
import { board, operations as boardOps } from "./board.generated.js";
import type { Conflict, Failure, PermissionDenied, Output as BoardOutput } from "./board.generated.js";
import { supply, operations as supplyOps } from "./supply.generated.js";
import { shop, operations as shopOps } from "./shop.generated.js";
import type { Access, Input, Output, Path, Query, Responses, ShopClient } from "./shop.generated.js";
import { orderRequests, operations as requestOps } from "./orderRequests.generated.js";
import type { RequestHeaders, ResponseHeaders } from "./orderRequests.generated.js";
import { agenda, operations as agendaOps } from "./agenda.generated.js";
import type { Access as AgendaAccess } from "./agenda.generated.js";
import { connectGenerated, InvalidInput, Problem, type Send } from "./wire.js";

export async function checkClients(send: Send, csrf: () => string | undefined) {
  const posts = await connectGenerated("board", board, boardOps, send, csrf);
  const profile = await posts.session();
  const userId: string | undefined = profile.user?.id;
  // @ts-expect-error A session can have no signed-in account.
  profile.user.id;
  const page = await posts.articles_list({ published: false, page: 1, lang: "en" });
  const more: boolean = page.has_next;
  const article: BoardOutput<"articles_detail"> = await posts.articles_detail("42");
  // @ts-expect-error The server can omit a column under the row policy.
  const id: string = article.id;
  const note: string | null | undefined = article.review_note;
  const saved = await posts.articles_update("42", { version: 1, review_note: null });
  if (saved !== undefined) saved.title?.trim();
  // @ts-expect-error A successful update may return an empty 204.
  saved.title;
  // @ts-expect-error A change needs a revision.
  await posts.articles_update("42", { title: "Draft" });
  // @ts-expect-error A revision alone is not an edit.
  await posts.articles_update("42", { version: 1 });
  // @ts-expect-error Write inputs do not grant access to returned author data.
  await posts.articles_update("42", { version: 1, author: {} });
  // @ts-expect-error An optional input must be omitted or supplied with a supported value.
  await posts.articles_update("42", { version: 1, title: undefined });
  // @ts-expect-error Numeric route keys are not lossless.
  await posts.articles_detail(42);
  // @ts-expect-error The language list comes from this deployment.
  await posts.articles_list({ lang: "xx" });

  const catalog = await connectGenerated("supply", supply, supplyOps, send);
  await catalog.names({ page: 2 });
  const item = (await catalog.catalog({ q: "book" })).items[0];
  const sku: string | undefined = item?.sku;
  // @ts-expect-error The earlier catalog does not accept free text search.
  await catalog.names({ q: "book" });
  // @ts-expect-error The public projection never includes warehouse stock.
  item?.on_hand;

  const store: ShopClient = await connectGenerated("shop", shop, shopOps, send, csrf);
  const access: Access<"place"> = "session";
  const path: Path<"place"> = { org: "9007199254740993" };
  const query: Query<"orders"> = { page: 1 };
  const products = await store.products(path.org, query);
  const product = products.items[0];
  if (product) {
    const price: string = product.price_minor;
    const category: string | undefined = product.category?.name;
    // @ts-expect-error A category can be null even when the property is required.
    product.category.name;
  }
  const input: Input<"place"> = {
    idempotency_key: "demo-cart",
    lines: [{ product_id: "1", quantity: "3" }],
  };
  const order: Output<"place"> = await store.place(path.org, input);
  const status: 200 | 201 = order.status;
  const receipt: Responses<"place">[201] = order.body;
  const total: string = receipt.total_minor;
  const history = await store.orders(path.org, query);
  const orderId: string | undefined = history.items[0]?.id;
  // @ts-expect-error Amounts and quantities are exact decimal strings.
  const invalidAmount: number = receipt.total_minor;
  // @ts-expect-error Each order must have at least one line.
  await store.place(path.org, { ...input, lines: [] });
  // @ts-expect-error Quantity must remain a string inside the nested row.
  await store.place(path.org, { ...input, lines: [{ product_id: "1", quantity: 3 }] });
  // @ts-expect-error An organization path is mandatory.
  await store.orders();
  // @ts-expect-error Only a numeric page is supported.
  await store.products(path.org, { page: "1" });

  const tracking = await connectGenerated("orderRequests", orderRequests, requestOps, send, csrf);
  const submission = await tracking.submit(path.org, input);
  const accepted: 200 | 202 = submission.status;
  const monitor: string = submission.body.status_url;
  const progress = await tracking.progress(path.org, submission.body.id);
  const tag: ResponseHeaders<"progress"> = progress.headers;
  const headers: RequestHeaders<"progress"> = { "If-None-Match": tag.ETag };
  const checked = await tracking.progress(path.org, submission.body.id, { lang: "en" }, headers);
  if (checked.status === 304) {
    const noBody: undefined = checked.body;
    // @ts-expect-error A 304 carries no JSON representation.
    checked.body.approved;
  } else {
    const modified: 200 = checked.status;
    const approved: boolean = checked.body.approved;
  }
  // @ts-expect-error A normal receipt client has no tracking operations.
  await store.progress(path.org, "1");
  // @ts-expect-error The generated method only accepts the declared condition.
  await tracking.progress(path.org, "1", {}, { "X-Other": "value" });
  // @ts-expect-error The validator is a header, never a query parameter.
  await tracking.progress(path.org, "1", { "If-None-Match": tag.ETag });
  // @ts-expect-error An acceptance is distinct from a creation receipt.
  const created: 201 = submission.status;

  const inquiries = await connectGenerated("agenda", agenda, agendaOps, send, csrf);
  const guest: AgendaAccess<"inquiry"> = agendaOps.inquiry.access;
  await inquiries.inquiry({ subject: "Schedule", message: "When is the event?" });
  const received: boolean = (await inquiries.inquiry({ subject: "Seats", message: "Any seats?", contact: null })).received;
  // @ts-expect-error A guest submission still requires its declared subject.
  await inquiries.inquiry({ message: "When?" });
  // @ts-expect-error A guest operation does not become a public read.
  const notPublic: AgendaAccess<"inquiry"> = "public";

  const busy: Failure<"login", 429 | 503> = new Problem(429, { code: "rate_limited" });
  const retry: string | undefined = busy.retry_after;
  // @ts-expect-error A Retry-After header may be an HTTP date or absent.
  const seconds: number = busy.retry_after;
  const conflict: Conflict<"articles_update"> = new Problem(409, { code: "stale_version" });
  const denied: PermissionDenied<"articles_update"> = new Problem(403, { code: "forbidden" });
  const field = new Problem(422, { code: "validation_failed", errors: [
    { code: "invalid_type", path: ["lines", "1", "quantity"] },
  ] });
  const segment: string | undefined = field.errors[0]?.path[1];
  const localPath: string[] = new InvalidInput("body", ["lines", "0", "quantity"]).path;
  // @ts-expect-error A permission error is distinct from a version conflict.
  const stale: Conflict<"articles_update"> = denied;
  // @ts-expect-error Error path positions use strings, including array indices.
  new InvalidInput("body", ["lines", 0, "quantity"]);
}
