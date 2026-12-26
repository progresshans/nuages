import { operations, supply } from "./supply.generated.js";
import { connectGenerated } from "./wire.js";

// Only public reads, no login or staff inventory operations in this client.
export function connectSupply(send = fetch) {
  return connectGenerated("supply", supply, operations, send);
}
