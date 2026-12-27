import { createElement } from "react";
import { createRoot } from "react-dom/client";

// Keep the entry separate so React can refresh component exports without
// mounting a second root and discarding in-progress edits.
export function mount(App) {
  createRoot(document.getElementById("root")).render(createElement(App));
}
