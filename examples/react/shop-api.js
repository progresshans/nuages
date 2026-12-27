import { browserSession } from "./browser-session.js";
import { operations, shop } from "./shop.generated.js";
import { OutcomeUnknown, SessionChanged } from "./wire.js";

// Only the generated client knows paths, response schemas and path encoding.
export async function connectShop(send = fetch) {
  const { client, account, once, read, userId } =
    await browserSession("shop", shop, operations, send);
  return {
    ...account,
    products: (org, query) => read(() => client.products(org, query)),
    orders: (org, query) => read(() => client.orders(org, query)),
    place(intent, lang) {
      return once("checkout", async () => {
        if (!userId() || intent.owner !== userId()) throw new SessionChanged();
        const result = await read(() => client.place(intent.org, intent.body, lang ? { lang } : {}));
        if (result.body.organization_id !== intent.org) throw new OutcomeUnknown();
        return result;
      });
    },
  };
}
