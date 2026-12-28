import { browserSession } from "./browser-session.js";
import { operations, shop } from "./shop.generated.js";
import { OutcomeUnknown, SessionChanged } from "./wire.js";

// Only the generated client knows paths, response schemas and path encoding.
export async function connectShop(send = fetch) {
  return desk(await browserSession("shop", shop, operations, send));
}

function desk({ client, account, once, read, userId }) {
  const submit = client.submit ?? client.place;
  return {
    ...account,
    products: (org, query) => read(() => client.products(org, query)),
    orders: (org, query) => read(() => client.orders(org, query)),
    place(intent, lang) {
      return once("checkout", async () => {
        if (!userId() || intent.owner !== userId()) throw new SessionChanged();
        const result = await read(() => submit(intent.org, intent.body, lang ? { lang } : {}));
        if (client.place && result.body.organization_id !== intent.org) throw new OutcomeUnknown();
        return result;
      });
    },
  };
}

// Only the explicit tracking screen loads this profile. Revalidate one
// representation at a time, within the current browser session only.
export async function connectOrderRequests(send = fetch) {
  const { orderRequests, operations } = await import("./orderRequests.generated.js");
  let cache = {};
  const session = await browserSession("orderRequests", orderRequests, operations, send, () => {
    cache = {};
  });
  return {
    ...desk(session),
    async progress(org, id, lang) {
      const owner = session.userId();
      if (!owner) throw new SessionChanged();
      const state = cache;
      const request = {};
      state.latest = request;
      const key = JSON.stringify([owner, org, id, lang]);
      const prior = state.last?.key === key ? state.last : undefined;
      const headers = prior ? { "If-None-Match": prior.tag } : {};
      try {
        // Resolve the generated path. Never follow a URL from a receipt.
        const result = await session.read(() =>
          session.client.progress(org, id, lang ? { lang } : {}, headers));
        if (state !== cache) throw new SessionChanged();
        if (result.status === 200 && result.body.id !== id) throw new Error("Unexpected order id");
        const approved = result.status === 304 ? prior.approved : result.body.approved;
        if (state.latest === request) state.last = { key, tag: result.headers.ETag, approved };
        return { status: result.status, approved };
      } catch (error) {
        if (state.latest === request) state.last = undefined;
        throw error;
      }
    },
  };
}
