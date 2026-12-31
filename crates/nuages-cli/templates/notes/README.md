# Personal notes

Each account can read, create, edit and delete its own notes.
The first migration sets up accounts and the notes table in SQLite.

```sh
nuages check
nuages migrations make
nuages migrations plan
nuages migrations apply
nuages run
```

Keep the Nuages source at the path in `Cargo.toml` or use a compatible
reviewed Git revision. Commit this app's `Cargo.lock` and migrations.
The same commands work through `cargo run -- <command>`.

[src/models.rs](src/models.rs) defines the data. [src/routes.rs](src/routes.rs)
keeps owner checks next to the collection. [src/lib.rs](src/lib.rs) assembles the app.
After changing storage fields, review `nuages migrations make --dry-run`,
then make, review and apply the migration. To add a module, include the
crate in your dependencies and call its installer from `app()`. See the
[Desk Kit example](https://github.com/progresshans/nuages/tree/main/examples/desk-kit).
The [Nuages template notices](licenses/nuages/NOTICE.md) accompany these files.
