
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

Local password failure counting is opt-in. The Board template calls
`.login_failure_limit(10, 300)` on its `Accounts` builder. A local limit
counts failures per normalized identifier across processes using the same
database. Successful sign-ins and unavailable capacity leave the count
unchanged.

Run `nuages check --deploy` to see whether a policy is missing. Only choose
`.external_login_limit()` if your application or gateway protects every
password login path. Deployment checks then remind you to verify coverage.

Use `.account_action_limit(3, 300)` to set a separate window for operations
such as recovery requests and email verification. Each operation has its own
counter. Local staff factors and recovery limits still apply without a local
password failure limit.

Honor `Retry-After` on a 429 response. For a 503, compare
`app.auth()?.password_snapshot()` with `app.metrics().database_snapshot()`.
