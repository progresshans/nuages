import { createContext } from "react";

// Keep the provider's identity stable across component-only updates.
export const Language = createContext("en");
