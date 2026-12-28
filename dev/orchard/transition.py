"""P66 → reader → unchanged application → migrated Orchard. Synthetic databases only."""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import secrets
import tempfile

from client import COSTS, PASSWORDS, TICKETS, Browser, check, command, path, repair, serve
from rehearse import cost_report, digest, prepare
from repairs import INDEX, STOCK, compare, existing, inventory, operate, stock
from stores import instance

ROOT = Path(__file__).resolve().parent
INSTALLED = ROOT / "p66/orchard/migrations"
NEXT = "orchard.0008_owner_queue"


def profiles(store):
    # The test observes only the two profile identifiers. Do not extract hashes.
    with store.connection() as (_, cur):
        cur.execute("SELECT username, CASE "
                    "WHEN password_hash LIKE '$argon2id$v=19$m=19456,t=2,p=1$%' THEN 19 "
                    "WHEN password_hash LIKE '$argon2id$v=19$m=7168,t=5,p=1$%' THEN 7 "
                    "ELSE 0 END FROM nuages_user")
        return {name: int(size) for name, size in cur.fetchall()}


def verify_browsers(url, author, customer, location):
    author.resume(url)
    customer.resume(url)
    assert author.identity["id"] != customer.identity["id"]
    assert author.json(path(1))["location"] == location
    customer.request(path(1), status=404)
    assert not customer.json(TICKETS)["items"]
    customer.request(COSTS, status=403)


@contextmanager
def mixed_accounts(store, current, reader, author):
    PASSWORDS["new_owner"] = secrets.token_urlsafe(24)
    try:
        with serve(store, current) as url:
            customer = Browser(url, "new_owner", True)
            verify_browsers(url, author, customer, "Room 4")
        expected = {name: (7 if name == "new_owner" else 19) for name in PASSWORDS}
        assert profiles(store) == expected
        # Back out to the compatible reader before adding new DDL. Do not
        # use the original P66 binary for a DB that already has new hashes.
        with serve(store, reader) as url:
            verify_browsers(url, author, customer, "Room 4")
            assert Browser(url, "new_owner").identity == customer.identity
            assert Browser(url, "author").identity == author.identity
        assert profiles(store) == expected
        yield customer
    finally:
        del PASSWORDS["new_owner"]


def advance(store, new):
    before, parts = store.state(), inventory(store)
    args = ("migrations", "make", "--app", "orchard", "--name", NEXT.split(".")[1],
            "--depends", STOCK)
    command(store, new, *args, "--dry-run")
    command(store, new, *args)
    def last():
        status = json.loads(command(store, new, "migrations", "status", "--json"))
        entry = status["entries"][-1]
        assert entry["app"] == {"app": "orchard", "name": "0008_owner_queue"}
        return entry
    pending = last()
    assert pending["state"] == "pending"
    apply = ("migrations", "apply", "--target", NEXT)
    command(store, new, "migrations", "plan", "--target", NEXT)
    with store.block_migration(index=True) as blocker:
        failure = (r"\bLockBusy\b" if store.engine == "pg" else
                   "unavailable|database is locked|lockbusy|lock_busy|lock is busy|lock timeout")
        command(store, new, *apply, failure=failure)
    assert store.state() == before and inventory(store) == parts and last() == pending
    assert "Applied 1 migration" in command(store, new, *apply)
    assert "Applied 0 migration" in command(store, new, *apply)
    applied = last()
    assert applied["state"] == "applied" and applied["checksum"] == pending["checksum"]
    after = store.state()
    assert len(after["history"]) == 9 and after["history"][:-1] == before["history"]
    assert all(before[k] == after[k] for k in before.keys() - {"history"})
    command(store, new, "migrations", "revert", "--unapply", INDEX, failure="irreversible")
    assert store.state() == after and inventory(store) == parts
    check(store, new)
    return blocker, applied["checksum"]


def run(temp, engine, checkout, programs):
    old, reader, unchanged, new = programs
    with instance(temp, "p66_live", engine, checkout) as live:
        count = compare(live, [old, reader, unchanged])
        assert compare(live, [old, unchanged, new]) == count
        installed = existing(live, old, reader, INSTALLED, 8)
        stock(live, old)
        # Keep the ordinary browser that signs in before the writer change.
        with serve(live, old) as url:
            author = Browser(url, "author")
        ledger = inventory(live)
        before = live.state()
        assert installed["history"] == before["history"]
        assert profiles(live) == dict.fromkeys(PASSWORDS, 19)
        backup = live.backup()
        assert "Applied 0 migration" in command(live, unchanged, "migrations", "apply")
        check(live, unchanged)
        with serve(live, unchanged) as url:
            author.resume(url)
            cost_report(Browser(url, "operator"), dict(before["costs"]))
            Browser(url, "peer").request(path(1), status=404)
        assert live.state() == before and inventory(live) == ledger
        with mixed_accounts(live, unchanged, reader, author) as customer:
            blocker, checksum = advance(live, new)
            with serve(live, new) as url:
                verify_browsers(url, author, customer, "Room 4")
                assert Browser(url, "new_owner").identity == customer.identity
        upgraded = operate(live, new)
        assert profiles(live) == dict.fromkeys((*PASSWORDS, "new_owner"), 7)
        user_ids = {name: str(key) for key, name, *_ in upgraded["users"]}
        for browser in (author, customer):
            assert user_ids[browser.identity["username"]] == browser.identity["id"]
        # A successful rehash must leave the author's original session alive.
        with serve(live, new) as url:
            verify_browsers(url, author, customer, "Studio")
        assert inventory(live) == ledger
        assert upgraded["history"][:-1] == before["history"]
        assert upgraded["audit"][:len(before["audit"])] == before["audit"]
        with instance(temp, "p66_restored", engine, checkout) as restored:
            prepare(restored, INSTALLED, old)
            restored.restore(backup)
            check(restored, old)
            assert restored.state() == before and inventory(restored) == ledger
            assert profiles(restored) == dict.fromkeys(PASSWORDS, 19)
            with serve(restored, old) as url:
                author = Browser(url, "author")
                assert author.json(path(1))["location"] == "Room 4"
                created = author.json(TICKETS, repair("Restored P66"), 201)
                assert int(created["id"]) > before["tickets"][-1][0]
                assert author.json(path(created["id"])) == created
            assert restored.state()["tickets"][:-1] == before["tickets"]
        assert live.state() == upgraded and inventory(live) == ledger
        return dict(engine=engine, version=live.version(), http_operations=count,
                    preserved_history=8, checksum=checksum, blocked_by=blocker,
                    pending_unchanged=True, resumed_steps=[1, 0], irreversible_refused=True,
                    installed_accounts=len(before["users"]), compatible_rollback=True,
                    mixed_profiles=True, retained_sessions=2, compact_accounts=len(upgraded["users"]),
                    audit=len(upgraded["audit"]), delivered=1, reservations=len(ledger[1]),
                    restored_write_id=created["id"], original_unchanged=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", choices=("sqlite", "pg", "mysql"))
    parser.add_argument("checkout", type=Path)
    parser.add_argument("binaries", type=Path, nargs=4)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python assertions are required")
    programs = [p.resolve(strict=True) for p in args.binaries]
    hashes = [digest(p) for p in programs]
    assert len(set(hashes)) == 4
    with tempfile.TemporaryDirectory(prefix="orchard-transition-") as scratch:
        result = run(Path(scratch).resolve(), args.engine, args.checkout.resolve(), programs)
        assert [digest(p) for p in programs] == hashes
        result["binaries"] = dict(zip(("p66", "reader", "unchanged", "app"), hashes))
        print("P66 transition", json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
