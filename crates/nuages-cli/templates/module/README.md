# __PACKAGE__

This library provides private entries to one or more Nuages applications.
Each application uses its own accounts, database, audit log and migration
history. The template expects the built-in integer-keyed `User` account.
Keep the host and this library on the same Nuages checkout or Git revision.

__INSTALL__

## Try the installed module

Sign in to the host. With the HTML feature, open `/__SLUG__/new/` to add
an entry and `/__SLUG__/` to search by title. In either host, use its
current session and send Origin and X-CSRF-Token on browser writes.

| Action | Request |
| --- | --- |
| Create | `POST /api/__SLUG__/` with `{"title":"First","body":"A note"}` |
| List or search | `GET /api/__SLUG__/?q=First` |
| Read | `GET /api/__SLUG__/{id}/` |
| Edit | `PATCH /api/__SLUG__/{id}/` with `{"title":"Updated","version":1}` |
| Delete | `DELETE /api/__SLUG__/{id}/?version=2` |

Use the string ID and numeric version returned by the server. After a
409 response, read the current row before deciding whether to retry.
The server assigns the owner. Other accounts cannot read or modify that
entry. The host records changes under `__MODULE__.entries`.

Review each application's generated migrations before applying them and
commit those files with its dependency changes. This library has no
standalone migration directory. The default SQLite feature supports local
`cargo check` inside the library. The consuming host selects the database.

The original template includes [Nuages notices](licenses/nuages/NOTICE.md).
