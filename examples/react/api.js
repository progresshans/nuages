import { board, operations } from "./board.generated.js";
import { browserSession } from "./browser-session.js";
import { changes } from "./draft.js";
export { Pending } from "./browser-session.js";
export { InvalidInput, OutcomeUnknown, Problem, SessionChanged } from "./wire.js";

function article(value) {
  return Object.fromEntries(["id", "title", "content", "author", "published", "version"]
    .filter(key => Object.hasOwn(value, key))
    .map(key => [key, value[key]]));
}

export async function connect(send = fetch) {
  const { client, once, read, account } = await browserSession("board", board, operations, send);
  return {
    ...account,
    async list(page = 1) {
      const data = await read(() => client.articles_list({ page }));
      return { page: data.page, hasNext: data.has_next, items: data.items.map(article) };
    },
    async detail(id) {
      return article(await read(() => client.articles_detail(id)));
    },
    update(base, draft) {
      return once(`article:${base.id}`, async () => {
        const body = { ...changes(base, draft), version: base.version };
        const row = await read(() => client.articles_update(base.id, body));
        return row === undefined ? undefined : article(row);
      });
    },
  };
}
