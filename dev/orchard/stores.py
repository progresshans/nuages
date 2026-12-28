"""Temporary Orchard databases. Only the selected checkout creates server credentials."""
from contextlib import closing, contextmanager
from decimal import Decimal
import os
import re
import runpy
import sqlite3
from urllib.parse import parse_qsl, urlsplit


@contextmanager
def instance(homes, name, engine, checkout):
    home = homes / name
    home.mkdir(mode=0o700)
    if engine == "sqlite":
        yield Store(home, engine)
        return
    # Use this checkout's project, temporary accounts, TLS roots and cleanup.
    helper = runpy.run_path(str(checkout / "db"))
    service = helper["ALIASES"][engine]
    with helper["isolated"](service) as account:
        yield Store(home, engine, account, helper["transfer"], service)


class Store:
    def __init__(self, home, engine, account=None, transfer=None, service=None):
        self.home = home
        self.engine = engine
        self.account = account
        self.transfer = transfer
        self.service = service
        self.file = home / ".local/nuages.sqlite3"
        self.env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG", "LC_ALL")
                    if k in os.environ}
        self.env["NUAGES_BIND"] = "127.0.0.1:0"
        if account:
            url, user, _ = account
            u = urlsplit(url)
            assert u.hostname == "127.0.0.1" and u.port and u.username == user
            assert re.fullmatch("rwft[a-f0-9]{20}", user) and u.path == "/" + user
            options = dict(parse_qsl(u.query, strict_parsing=True))
            if engine == "pg":
                assert u.scheme == "postgresql" and options["sslmode"] == "verify-full"
                assert options["sslrootcert"] and len(options) == 2
            else:
                assert u.scheme == "mysql" and options["ssl-mode"] == "VERIFY_IDENTITY"
                assert options["ssl-ca"] and len(options) == 2
            self.env["DATABASE_URL"] = url

    @contextmanager
    def connection(self, write=False):
        if self.engine == "sqlite":
            # Do not create an empty database if the application failed to install.
            conn = sqlite3.connect(self.file.as_uri() + "?mode=rw", uri=True)
            if not write:
                conn.execute("PRAGMA query_only = ON")
        elif self.engine == "pg":
            import psycopg
            conn = psycopg.connect(self.account[0])
        else:
            import MySQLdb
            u = urlsplit(self.account[0])
            ca = dict(parse_qsl(u.query))["ssl-ca"]
            conn = MySQLdb.connect(host=u.hostname, port=u.port, user=u.username,
                                   passwd=u.password, db=u.username, charset="utf8mb4",
                                   ssl={"ca": ca}, ssl_mode="VERIFY_IDENTITY")
        with closing(conn), closing(conn.cursor()) as cur:
            yield conn, cur

    def version(self):
        query = {"sqlite": "SELECT sqlite_version()", "pg": "SHOW server_version",
                 "mysql": "SELECT VERSION()"}[self.engine]
        with self.connection() as (_, cur):
            cur.execute(query)
            return cur.fetchone()[0].split()[0]

    def cost_rows(self, rows, columns):
        column = next((c for c in columns if c[1] == "estimated_cost"), None)
        if column is None:
            return []
        # SQLite stores exact minor units. On both server engines inspect the
        # physical catalog and read a real decimal, never a floating point sum.
        if self.engine == "sqlite":
            assert column[2:4] == ("INTEGER", 0)
        else:
            kind = "numeric" if self.engine == "pg" else "decimal"
            assert column[2:4] == ("YES", kind)
            schema = "'public'" if self.engine == "pg" else "DATABASE()"
            assert rows("SELECT numeric_precision,numeric_scale FROM information_schema.columns "
                        f"WHERE table_schema={schema} AND table_name='orchard_ticket' "
                        "AND column_name='estimated_cost'") == [(12, 2)]
        costs = []
        for ticket, amount in rows("SELECT id,estimated_cost FROM orchard_ticket ORDER BY id"):
            if amount is not None:
                if self.engine == "sqlite":
                    assert isinstance(amount, int)
                    amount = Decimal(amount).scaleb(-2)
                assert isinstance(amount, Decimal) and amount.as_tuple().exponent == -2
                amount = str(amount)
            costs.append((ticket, amount))
        return costs

    def state(self):
        # Never retain passwords, session tokens, reset links or cookie values.
        with self.connection() as (_, cur):
            def rows(query):
                cur.execute(query)
                return list(cur.fetchall())

            if self.engine == "sqlite":
                assert rows("PRAGMA integrity_check") == [("ok",)]
                assert not rows("PRAGMA foreign_key_check")
                cols = rows("PRAGMA table_info(orchard_ticket)")
                journal = rows("SELECT id,checksum,status,completed_steps,applied_at "
                               "FROM nuages_migrations ORDER BY id")
                rights = rows("SELECT group_name,permission FROM nuages_permission ORDER BY 1,2")
                members = rows("SELECT user_id,group_name FROM nuages_membership ORDER BY 1,2")
            else:
                schema = "'public'" if self.engine == "pg" else "DATABASE()"
                cols = rows("SELECT ordinal_position,column_name,is_nullable,data_type "
                            f"FROM information_schema.columns WHERE table_schema={schema} "
                            "AND table_name='orchard_ticket' ORDER BY ordinal_position")
                journal = rows("SELECT id,checksum,status,completed_steps,ddl_checksum,"
                               "catalog_checksum,applied_at FROM nuages_migrations ORDER BY id")
                rights = rows("SELECT g.group_name,p.permission FROM nuages_permission p "
                              "JOIN nuages_auth_group g ON g.group_key=p.group_key ORDER BY 1,2")
                members = rows("SELECT m.user_id,g.group_name FROM nuages_membership m "
                               "JOIN nuages_auth_group g ON g.group_key=m.group_key ORDER BY 1,2")
            assert cols and all(entry[2] == "applied" for entry in journal)
            costs = self.cost_rows(rows, cols)
            # Keep delivered_at last on every engine. MySQL also persists an
            # opaque uniqueness key which must survive backup and delivery.
            event_key = "event_key" if self.engine == "mysql" else "NULL"
            return {
                "tickets": rows("SELECT id,owner_id,subject,location,details,status,priority,"
                                "version,asset_tag FROM orchard_ticket ORDER BY id"),
                "visits": rows("SELECT id,follow_up FROM orchard_ticket ORDER BY id"),
                "costs": costs,
                "columns": cols,
                "history": journal,
                "audit": rows("SELECT * FROM nuages_audit ORDER BY id"),
                "events": rows("SELECT id,resource,object_id,action,version,attempts,ready_at,"
                               f"{event_key},delivered_at FROM nuages_outbox ORDER BY id"),
                "delivered": rows("SELECT event_id,delivered_at FROM nuages_notification ORDER BY event_id"),
                "notes": rows("SELECT * FROM notes_note ORDER BY id"),
                "module": rows("SELECT * FROM requests_log_entry ORDER BY id"),
                "users": rows("SELECT id,username,active,staff,auth_version FROM nuages_user ORDER BY id"),
                "members": members,
                "permissions": rights,
                "account_changes": rows("SELECT * FROM nuages_account_audit ORDER BY id"),
            }

    def audit(self, request_id, actor, ticket, name, version, changed):
        import json
        marker = "?" if self.engine == "sqlite" else "%s"
        with self.connection() as (_, cur):
            cur.execute("SELECT u.username,e.resource,e.object_id,e.action,e.version,e.changed_fields "
                        "FROM nuages_audit e JOIN nuages_user u ON u.id=e.actor_id "
                        f"WHERE e.request_id={marker}", (request_id,))
            matches = cur.fetchall()
            assert len(matches) == 1
            user, resource, key, action, revision, fields = matches[0]
            assert resource == "orchard.tickets"
            assert (user, int(key), action, revision) == (actor, ticket, name, version)
            assert json.loads(fields) == changed

    def backup(self):
        # Server dumps may contain password hashes. Keep them in memory only.
        if self.account:
            return self.transfer(self.service, self.account, "dump")
        copy = self.home.parent / "checkpoint.sqlite3"
        with self.connection() as (db, _), closing(sqlite3.connect(copy)) as dest:
            db.backup(dest)
        return copy

    def restore(self, checkpoint):
        if self.account:
            self.transfer(self.service, self.account, "restore", checkpoint)
            return
        self.file.parent.mkdir(mode=0o700, exist_ok=True)
        assert not self.file.exists()
        # A closed SQLite WAL backup can need new sidecars on first read.
        # Open only our existing private copy, enable query-only mode and
        # include committed WAL frames. Never ignore a live WAL.
        with closing(sqlite3.connect(checkpoint.as_uri() + "?mode=rw", uri=True)) as src, \
                closing(sqlite3.connect(self.file)) as dst:
            src.execute("PRAGMA query_only=ON")
            assert src.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
            src.backup(dst)

    @contextmanager
    def block_migration(self, *, index=False):
        # Keep the database-specific lock for the entire failed CLI call.
        with self.connection(write=True) as (db, cur):
            if self.engine == "sqlite":
                cur.execute("BEGIN IMMEDIATE")
                try:
                    yield "sqlite writer"
                finally:
                    db.rollback()
            elif self.engine == "pg":
                from psycopg import sql
                cur.execute("SELECT current_database(),current_user")
                assert cur.fetchone() == (self.account[1], self.account[1])
                # Only the disposable database we own. Never alter the server
                # or another role. The applying process uses a new connection.
                name = sql.Identifier(self.account[1])
                cur.execute(sql.SQL("ALTER DATABASE {} SET lock_timeout = '1s'").format(name))
                db.commit()
                try:
                    # CREATE INDEX can coexist with readers, but not this
                    # writer. Keep the original reader for ALTER TABLE.
                    cur.execute("LOCK TABLE orchard_ticket IN ROW EXCLUSIVE MODE" if index
                                else "LOCK TABLE orchard_ticket IN ACCESS SHARE MODE")
                    yield "postgres table lock"
                finally:
                    db.rollback()
                    cur.execute(sql.SQL("ALTER DATABASE {} RESET lock_timeout").format(name))
                    db.commit()
            else:
                # MySQL serializes DDL with a database-specific session lock.
                key = "SHA2(CONCAT('nuages:',DATABASE()),256)"
                cur.execute(f"SELECT GET_LOCK({key},0)")
                assert cur.fetchone()[0] == 1
                try:
                    yield "mysql migration lock"
                finally:
                    cur.execute(f"SELECT RELEASE_LOCK({key})")
                    assert cur.fetchone()[0] == 1
