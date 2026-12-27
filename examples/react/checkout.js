import { maxKey } from "./openapi.js";
import { InvalidInput } from "./wire.js";

// Keep IDs and quantities as canonical decimal strings through the wire.
export function positive(value) {
  return typeof value === "string" && value.length <= maxKey.length &&
    /^[1-9][0-9]*$/.test(value) && (value.length < maxKey.length || value <= maxKey);
}

export function stepQuantity(value, delta) {
  if (!positive(value) || (delta !== -1 && delta !== 1)) return null;
  const next = String(BigInt(value) + BigInt(delta));
  return positive(next) ? next : null;
}

export function money(minor, currency, lang) {
  if (minor == null) return "—";
  if (!/^[A-Z]{3}$/.test(currency)) return currency + " " + minor;
  const format = new Intl.NumberFormat(lang, { style: "currency", currency });
  const digits = format.resolvedOptions().maximumFractionDigits;
  const divisor = 10n ** BigInt(digits);
  const amount = BigInt(minor);
  // Formatting the whole part as bigint also works above 2^53. Keep the
  // currency's separators, symbol and fraction width from Intl.
  return format.formatToParts(amount / divisor)
    .map(part => part.type === "fraction"
      ? String(amount % divisor).padStart(digits, "0") : part.value).join("");
}

export function estimate(rows) {
  const currency = rows[0]?.product.currency;
  if (rows.some(row => row.product.currency !== currency)) return { mixed: true };
  let sum = 0n;
  for (const { product, quantity } of rows) {
    if (!positive(quantity)) return { currency, minor: null };
    sum += BigInt(product.price_minor) * BigInt(quantity);
  }
  return { currency, minor: rows.length ? String(sum) : null };
}

export function lineIssue(error, index) {
  const matches = path => path?.[0] === "lines" && path[1] === String(index);
  if (error instanceof InvalidInput && matches(error.path)) return { path: error.path };
  return error?.errors?.find(issue => matches(issue.path));
}

// A request is a snapshot. A lost response must use this exact key and body
// on a manual retry, even if refreshed prices or inventory have changed.
export function orderIntent(owner, org, rows, previous, key = () => crypto.randomUUID()) {
  if (!positive(owner) || !positive(org) || !rows.length) throw new InvalidInput("order");
  const lines = rows.map(({ product, quantity }, index) => {
    if (!positive(product.id) || !positive(quantity)) {
      const field = !positive(product.id) ? "product_id" : "quantity";
      throw new InvalidInput("body", ["lines", String(index), field]);
    }
    return Object.freeze({ product_id: product.id, quantity });
  });
  if (previous?.owner === owner && previous.org === org &&
      previous.body.lines.length === lines.length && lines.every((line, i) => {
        const saved = previous.body.lines[i];
        return saved.product_id === line.product_id && saved.quantity === line.quantity;
      })) return previous;
  return Object.freeze({
    owner, org,
    body: Object.freeze({ idempotency_key: key(), lines: Object.freeze(lines) }),
  });
}
