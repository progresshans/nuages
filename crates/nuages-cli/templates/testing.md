
## Run your first test

From the project root, run `cargo test --test ownership` with the default
SQLite feature. [The example](tests/ownership.rs) signs in two accounts,
checks that a private draft stays hidden, and tries a stale edit. It runs
through the app's router and uses its own temporary SQLite project. No
running server, configured database or existing migration files are needed.

When adding a field, update the model and the fields exposed by the schema,
then extend the test. Run `nuages migrations make --dry-run` to review the
storage change. Test upgrades separately on a copy of the old database.
Use `nuages migrations status --json` to compare the selected database with
the checked-in files and `nuages check --database` to verify an installation.

## Choose where login failures are limited

By default, local password login allows ten failed attempts per identifier
in a five-minute window. Successful sign-ins do not consume or reset this
budget. To change the window, add `.login_failure_limit(5, 300)` to the
`Accounts` builder. Use `.account_action_limit(3, 300)` to set a separate
limit for operations such as password reset requests and email verification.
Each operation has its own counter.

Only choose `.external_login_limit()` if your app or gateway enforces
equivalent protection on every password login path. `nuages check --deploy`
then reports a reminder. Staff factor checks, recovery limits and password
compute capacity still apply.

Honor `Retry-After` on a 429 response. For a 503, compare
`app.auth()?.password_snapshot()` with `app.metrics().database_snapshot()`.
The default login failure budget does not count unavailable capacity.
