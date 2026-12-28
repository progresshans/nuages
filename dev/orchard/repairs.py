"""Upgrade a deployed P58 repair desk to app-owned migrations and restore it."""
import argparse
import json
from pathlib import Path
import shutil
import tempfile

from client import (ASSETS, COSTS, LOG, NOTES, PASSWORDS, TICKETS, VISITS,
                    Browser, check, command, path, repair, serve)
from rehearse import EARLY, cost_report, digest, operations, prepare, schedule, staff_access
from stores import instance

ROOT = Path(__file__).resolve().parent
PREVIOUS = ROOT / "installed/orchard/migrations"
CURRENT = ROOT / "v0.6/orchard/migrations"
INDEX = "orchard.0007_open_visits"
STOCK = "supplies.0001_stock"


def compare(store, binaries):
    original, bridge, current = [operations(store, program) for program in binaries]
    assert len(original) == 28 and original.keys() == bridge.keys() == current.keys()
    for key, old in original.items():
        for attribute in ("operationId", "responses", "requestBody", "parameters", "security"):
            assert old.get(attribute) == bridge[key].get(attribute) == current[key].get(attribute), (
                key, attribute)
    return len(original)


def existing(store, old, bridge, migrations=PREVIOUS, count=6):
    prepare(store, migrations, old)
    assert f"Applied {count} migration" in command(store, old, "migrations", "apply")
    check(store, old)
    with serve(store, old) as url:
        author, peer, _, _ = (Browser(url, name, True) for name in PASSWORDS)
        author.json(NOTES, {"title": "Parts", "content": "Seal"}, 201)
        author.json(LOG, {"title": "Inspection", "body": "Bring a ladder"}, 201)
        one = author.json(TICKETS, {**repair("Wall panel"), "asset_tag": " gate-010 ",
                                    "follow_up": EARLY, "estimated_cost": "175.20"}, 201)
        two = peer.json(TICKETS, {**repair("Replacement lamp"), "estimated_cost": "0.00"}, 201)
        assert one["id"] == "1" and two["id"] == "2"
        assert not {"asset_tag", "follow_up", "estimated_cost"}.intersection(one)
        peer.request(path(1), status=404)
    command(store, old, "manage", "staff", "operator", "--group", "repair_desk",
            "--grant", "orchard.resolve")
    command(store, old, "manage", "staff", "observer")
    with serve(store, old) as url:
        desk = Browser(url, "operator")
        assert desk.json(path(2) + "resolve/", {"version": 1})["status"] == "resolved"
    before = store.state()
    assert len(before["history"]) == count and len(before["tickets"]) == 2
    assert before["costs"] == [(1, "175.20"), (2, "0.00")]
    assert len(before["events"]) == 1 and before["events"][0][-1] is None
    assert not before["delivered"]
    staff_access(before, "repair_desk")
    # First restart with only the runtime changed. No files have been appended yet.
    assert "Applied 0 migration" in command(store, bridge, "migrations", "apply")
    check(store, bridge)
    with serve(store, bridge) as url:
        assert Browser(url, "author").json(path(1)) == one
        cost_report(Browser(url, "operator"), dict(before["costs"]))
    assert store.state() == before
    return before


def migrate(store, new, before):
    folder = store.home / "migrations"
    shutil.copytree(CURRENT / "apps", folder / "apps")
    def graph(*args):
        return json.loads(command(store, new, "migrations", "graph", *args))
    ordered = graph("--target", STOCK)
    nodes = ordered["nodes"]
    assert ordered["prefix"] == {"id": 6, "checksum": before["history"][-1][1]}
    assert [f'{n["id"]["app"]}.{n["id"]["name"]}' for n in nodes] == [INDEX, STOCK]
    assert nodes[1]["dependencies"] == [nodes[0]["id"]]
    assert graph("--reverse", "--target", INDEX)["nodes"] == list(reversed(nodes))
    command(store, new, "migrations", "plan", "--target", STOCK)
    check(store, new, expected=False)
    with store.block_migration(index=True) as blocker:
        # The reversible index path takes SHARE ROW EXCLUSIVE before
        # issuing DDL. 55P03 at this stage is mapped to LockBusy. By
        # contrast the earlier ADD COLUMN in rehearse.py fails inside DDL.
        expected = (r"\bLockBusy\b" if store.engine == "pg"
                    else r"unavailable|database is locked|lockbusy|lock_busy|lock is busy|lock timeout")
        command(store, new, "migrations", "apply", "--target", STOCK, failure=expected)
    assert store.state() == before, "blocked graph upgrade changed the installed prefix"
    # Stop on a deliberate boundary and resume through the dependent target.
    assert "Applied 1 migration" in command(store, new, "migrations", "apply", "--target", INDEX)
    partial = store.state()
    assert partial["history"][:-1] == before["history"]
    assert partial["history"][-1][:2] == (7, nodes[0]["checksum"])
    status = command(store, new, "migrations", "status")
    assert any(STOCK in row and "pending" in row for row in status.splitlines())
    assert "Applied 1 migration" in command(store, new, "migrations", "apply", "--target", STOCK)
    assert "Applied 0 migration" in command(store, new, "migrations", "apply")
    plan = check(store, new)
    current = store.state()
    assert current["history"][:-1] == partial["history"]
    assert current["history"][-1][:2] == (8, nodes[1]["checksum"])
    for key in before.keys() - {"history"}:
        assert before[key] == partial[key] == current[key], key
    for action in ("plan", "revert"):
        command(store, new, "migrations", action, "--unapply", INDEX, failure="irreversible")
    assert store.state() == current
    return blocker, plan


def inventory(store):
    with store.connection() as (_, cursor):
        cursor.execute("SELECT id,code,stock,version FROM supplies_part ORDER BY id")
        parts = list(cursor.fetchall())
        cursor.execute("SELECT id,part_id,reference,quantity FROM supplies_reservation ORDER BY id")
        lines = list(cursor.fetchall())
    return parts, lines


def stock(store, new):
    def manage(name, *args):
        return json.loads(command(store, new, "app", "supplies." + name, "SEAL-1", *args))
    assert manage("add", "10")["stock"] == "10"
    saved = manage("reserve", "3", "JOB-001")
    assert saved == dict(code="SEAL-1", stock="7", reserved="3", reservations="1", replayed=False)
    before = inventory(store)
    assert manage("reserve", "3", "job-001") == dict(saved, replayed=True)
    for quantity, ref, error in (("2", "JOB-001", "reservation_mismatch"),
                                  ("8", "JOB-002", "insufficient_stock")):
        command(store, new, "app", "supplies.reserve", "SEAL-1", quantity, ref, failure=error)
        assert manage("status") == saved and inventory(store) == before
    assert manage("add", "2")["stock"] == "9"
    final = dict(saved, stock="1", reserved="11", reservations="2")
    assert manage("reserve", "8", "JOB-002") == final == manage("status")
    parts, lines = inventory(store)
    assert len(parts) == 1 and parts[0][2] == 1 and len(lines) == 2
    assert [(r[1], r[2], r[3]) for r in lines] == [
        (parts[0][0], "JOB-001", 3), (parts[0][0], "JOB-002", 8)]
    assert parts[0][2] + sum(line[3] for line in lines) == 12
    return final


def operate(store, new):
    with serve(store, new) as url:
        author, peer, desk, observer = (Browser(url, user) for user in PASSWORDS)
        assert author.json(ASSETS + "1/")["asset_tag"] == "GATE-010"
        assert author.json(VISITS + "1/")["follow_up"] == EARLY
        assert [t["id"] for t in author.json(TICKETS + "?q=panel")["items"]] == ["1"]
        assert not peer.json(TICKETS + "?q=panel")["items"]
        peer.request(path(1), status=404)
        for person in (author, peer, observer):
            person.request(COSTS, status=403)
        schedule(desk, [(EARLY, 1, 0)], desk=True)
        cost_report(desk, {1: "175.20", 2: "0.00"})
        before = store.state()
        invalid = author.request("/repairs/new/", {
            **repair("Door seal"), "asset_tag": "SEAL-2", "follow_up": "2034-01-10",
            "estimated_cost": "-7.35"}, 422, form=True)
        assert all(value in invalid for value in ("SEAL-2", "2034-01-10", "-7.35"))
        assert store.state() == before
        updated = author.json(path(1), {"location": "Studio", "version": 1}, method="PATCH")
        assert updated["version"] == 2 and "estimated_cost" not in updated
        store.audit(author.request_id, "author", 1, "edit", 2, ["location"])
        author.request(path(1), {"location": "Obsolete", "version": 1}, 409, "PATCH")
        assert author.json(path(1)) == updated
        assert "author" in desk.request("/admin/repairs/1/history/")
    assert "1 notification" in command(store, new, "jobs")
    delivered = store.state()
    assert len(delivered["delivered"]) == 1
    assert delivered["delivered"][0][0] == delivered["events"][0][0]
    assert "0 notification" in command(store, new, "jobs")
    with serve(store, new, workers=True) as url:
        author = Browser(url, "author")
        assert author.json(path(1)) == updated
        assert author.json(NOTES)["items"][0]["content"] == "Seal"
        assert author.json(LOG)["items"][0]["body"] == "Bring a ladder"
    assert store.state() == delivered
    return delivered


def run(engine, checkout, binaries, temp):
    old, bridge, new = binaries
    with instance(temp, "live", engine, checkout) as live:
        count = compare(live, binaries)
        before = existing(live, old, bridge)
        backup = live.backup()
        blocker, plan = migrate(live, new, before)
        saved = stock(live, new)
        upgraded = operate(live, new)
        ledger = inventory(live)
        with instance(temp, "fresh", engine, checkout) as fresh:
            prepare(fresh, CURRENT, new)
            assert "Applied 8 migration" in command(fresh, new, "migrations", "apply")
            assert check(fresh, new) == plan
            assert [row[:2] for row in fresh.state()["history"]] == [
                row[:2] for row in upgraded["history"]]
            assert inventory(fresh) == ([], [])
        with instance(temp, "recovered", engine, checkout) as reset:
            prepare(reset, PREVIOUS, old)
            reset.restore(backup)
            assert reset.state() == before
            check(reset, old)
            with serve(reset, old) as url:
                author = Browser(url, "author")
                assert author.json(path(1))["location"] == "Room 4"
                created = author.json(TICKETS, repair("Recovered only"), 201)
                assert int(created["id"]) > before["tickets"][-1][0]
                assert author.json(path(created["id"])) == created
            recovered = reset.state()
            assert recovered["tickets"][:-1] == before["tickets"]
            assert recovered["audit"][:-1] == before["audit"]
            assert not recovered["delivered"] and recovered["events"] == before["events"]
        assert live.state() == upgraded and inventory(live) == ledger
        return dict(engine=engine, version=live.version(), preserved_http_operations=count,
                    history=[6, 7, 8], blocked_by=blocker, preserved_on_failure=True,
                    resumed_steps=[1, 1, 0], irreversible_refused=True, fresh_constraints=True,
                    accounts=len(upgraded["users"]), tickets=len(upgraded["tickets"]),
                    audit=len(upgraded["audit"]), delivered=1, stock=saved, receipt_rollback=True,
                    restored_tickets=len(recovered["tickets"]), original_unchanged=True,
                    restored_new_id=created["id"], redisplay=True, stale=409)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", choices=("sqlite", "pg", "mysql"))
    parser.add_argument("old", type=Path)
    parser.add_argument("bridge", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("--checkout", type=Path, required=True)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Python assertions are required")
    programs = [binary.resolve(strict=True) for binary in (args.old, args.bridge, args.new)]
    hashes = [digest(path) for path in programs]
    assert len(set(hashes)) == 3
    for root in (ROOT / "v0.5/orchard/migrations", CURRENT):
        for previous in PREVIOUS.glob("*.json"):
            assert previous.read_bytes() == (root / previous.name).read_bytes()
    with tempfile.TemporaryDirectory(prefix="orchard-upgrade-") as scratch:
        result = run(args.engine, args.checkout.resolve(), programs, Path(scratch).resolve())
        assert [digest(path) for path in programs] == hashes
        result["binaries"] = dict(zip(("p58_v05", "candidate_v05", "candidate_v06"), hashes))
        print("Repair upgrade", json.dumps(result), flush=True)


if __name__ == "__main__":
    main()
