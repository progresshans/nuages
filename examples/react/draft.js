// Only fields edited since this version was opened belong in a PATCH.
export function changes(base, draft) {
  const delta = {};
  for (const field of ["title", "content"]) {
    if (Object.hasOwn(draft, field) && draft[field] !== base[field]) {
      delta[field] = draft[field];
    }
  }
  return delta;
}

// Start with the server copy. A differing edit on both sides requires a
// choice for that field before the result can become the next draft.
export function rebase(base, draft, latest, choices = {}) {
  const next = { title: latest.title, content: latest.content };
  const conflicts = [];
  let resolved = true;
  for (const [field, value] of Object.entries(changes(base, draft))) {
    if (latest[field] !== base[field] && latest[field] !== value) {
      conflicts.push(field);
      if (choices[field] === "server") continue;
      if (choices[field] !== "mine") resolved = false;
    }
    next[field] = value;
  }
  return { conflicts, draft: resolved ? next : null };
}
