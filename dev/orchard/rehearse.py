#!/usr/bin/env python3
"""Exercise Orchard 0.4 on P50 and the candidate, then upgrade to Orchard 0.5."""
import argparse
from collections import Counter
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import shutil
import tempfile
import time

from client import (
    ASSETS, CALENDAR, COSTS, COST_DESK, COST_EXPORT, DOWNLOAD, LOG, NOTES, PASSWORDS,
    SCHEDULE, SUMMARY, TICKETS, VISITS,
    Browser, check, command, path, repair, serve,
)
from stores import instance

ROOT = Path(__file__).resolve().parent
OLD = ROOT / "v0.4/orchard/migrations"
NEW = ROOT / "v0.5/orchard/migrations"
PREFIX, THROUGH = 5, 6
EARLY, LATE = "2032-02-28", "2032-02-29"
QUOTE = "9999999999.90"
# One resolution predates the backup. The second happens during the rollout.
RESOLUTIONS = [("orchard.tickets", 1, "orchard.resolve", 3),
               ("orchard.tickets", 6, "orchard.resolve", 2)]


def digest(file):
    result = hashlib.sha256()
    with file.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(chunk)
    return result.hexdigest()


def fingerprints(executables):
    stages = ("p50_v04", "candidate_v04", "candidate_v05")
    return {stage: digest(binary) for stage, binary in zip(stages, executables)}


def prepare(store, migrations, binary):
    shutil.copytree(migrations, store.home / "migrations")
    command(store, binary, "check")
    command(store, binary, "migrations", "check")


def operations(store, binary):
    document = json.loads(command(store, binary, "describe"))
    result = {(url, method): op for url, methods in document["paths"].items()
              for method, op in methods.items() if isinstance(op, dict) and "operationId" in op}
    assert len(result) == len({op["operationId"] for op in result.values()})
    return result


def compare_contracts(store, builds):
    original, bridge, current = (operations(store, exe) for exe in builds)
    assert len(original) == 27 and original.keys() == bridge.keys()
    assert original.keys() <= current.keys()
    added = {key: current[key]["operationId"] for key in current.keys() - original.keys()}
    assert added == {(COSTS, "get"): "orchard.repair_costs"}
    costs = current[COSTS, "get"]
    assert costs["security"] and costs["security"] == current[SCHEDULE, "get"]["security"]
    assert any(p["name"] == "page" and p["in"] == "query" for p in costs["parameters"])
    page = costs["responses"]["200"]["content"]["application/json"]["schema"]
    assert set(page["required"]) == {"items", "page", "has_next"}
    assert not page["additionalProperties"]
    assert page["properties"]["items"]["type"] == "array"
    for key, previous in original.items():
        for stage, candidate in (("bridge", bridge), ("current", current)):
            actual = deepcopy(candidate[key])
            if stage == "current" and key == (TICKETS, "post"):
                schema = actual["requestBody"]["content"]["application/json"]["schema"]
                assert "estimated_cost" not in schema["required"]
                cost = schema["properties"].pop("estimated_cost")
                assert cost["writeOnly"] and cost["format"] == "decimal"
                assert set(cost["type"]) == {"string", "null"}
                assert (cost["x-precision"], cost["x-scale"]) == (12, 2)
            for field in ("operationId", "responses", "requestBody", "parameters", "security"):
                assert previous.get(field) == actual.get(field), (stage, key, field)
    return {"preserved": len(original), "total": len(current),
            "added": sorted(added.values()), "optional_intake": "estimated_cost",
            "legacy_responses_identical": True}


def check_queue(browser, desk=False):
    tickets = browser.json(TICKETS)
    assets = browser.json(ASSETS)
    visits = browser.json(VISITS)
    for response in (tickets, assets, visits):
        assert not response["has_next"]
        assert all("estimated_cost" not in row for row in response["items"])
        assert {row["id"] for row in response["items"]} == {row["id"] for row in tickets["items"]}
    assert all("follow_up" not in e and "asset_tag" not in e for e in tickets["items"])
    assert all("follow_up" not in e for e in assets["items"])
    assert all("asset_tag" not in e for e in visits["items"])
    counts = Counter((row["status"], row["priority"]) for row in tickets["items"])
    tagged = Counter((row["status"], row["priority"]) for row in assets["items"]
                     if row["asset_tag"] is not None)
    groups = browser.json(SUMMARY)
    assert groups["groups"] == [
        {"status": s, "priority": p, "count": str(n), "tagged": str(tagged[s, p])}
        for (s, p), n in sorted(counts.items())]
    if desk:
        assert browser.json(DOWNLOAD) == groups


def schedule(browser, expected, desk=False):
    result = browser.json(SCHEDULE)
    assert result == {"days": [{"date": date, "requests": str(n), "urgent": str(urgent)}
                               for date, n, urgent in expected], "page": 1, "has_next": False}
    if desk:
        assert browser.json(CALENDAR) == result
        assert "visit-schedule.json" in browser.disposition
        assert browser.json(SCHEDULE + "?page=2") == {"days": [], "page": 2, "has_next": False}


def cost_report(operator, expected):
    tickets = operator.json(TICKETS)
    assert not tickets["has_next"]
    assert set(expected) == {int(t["id"]) for t in tickets["items"]}
    rows = [{"id": t["id"], "subject": t["subject"], "status": t["status"],
             "estimated_cost": expected[int(t["id"])]}
            for t in sorted(tickets["items"], key=lambda row: -int(row["id"]))]
    # Compare every key and value on both paths, including the first empty page.
    for i in range(0, len(rows) + 5, 5):
        number = i // 5 + 1
        suffix = f"?page={number}"
        page = {"items": rows[i:i+5], "page": number, "has_next": i + 5 < len(rows)}
        assert operator.json(COSTS + suffix) == page
        assert operator.json(COST_EXPORT + suffix) == page
        assert "repair-costs.json" in operator.disposition


def staff_access(state, group):
    people = {row[1]: (row[0], bool(row[3])) for row in state["users"]}
    assert people["operator"][1] and people["observer"][1] and not people["author"][1]
    assert state["members"] == [(people["operator"][0], group)]
    assert state["permissions"] == [(group, "orchard.resolve")]


def pending(state, expected):
    assert [event[1:5] for event in state["events"]] == expected
    assert all(event[-1] is None for event in state["events"])
    assert not state["delivered"]


def seed(store, old):
    assert f"{PREFIX} migration" in command(store, old, "migrations", "apply")
    check(store, old)
    with serve(store, old) as url:
        owner, peer, staff, _ = (Browser(url, user, True) for user in PASSWORDS)
        owner.json(NOTES, {"title": "Reminder", "content": "Bring keys"}, 201)
        owner.json(LOG, {"title": "Contact preference", "body": "Inbox"}, 201)
        one = owner.json(TICKETS, repair("Door closer"), 201)
        two = peer.json(TICKETS, repair("Lighting"), 201)
        three = owner.json(TICKETS, {**repair("Old gate"), "asset_tag": " gate-004 ",
                                     "follow_up": EARLY}, 201)
        assert [t["id"] for t in (one, two, three)] == ["1", "2", "3"]
        assert owner.json(ASSETS + "3/")["asset_tag"] == "GATE-004"
        assert owner.json(VISITS + "3/")["follow_up"] == EARLY
        peer.json(path(1), status=404)
        staff.json(path(1), status=404)
        owner.json(path(1) + "resolve/", {"version": 1}, 403)
        edited = owner.json(path(1), {"location": "Room 5", "version": 1}, method="PATCH")
        assert edited["version"] == 2
        owner.json(path(1), {"location": "stale", "version": 1}, 409, "PATCH")
    # Only the original P50 binary uses the legacy positional form.
    command(store, old, "manage", "staff", "operator", "orchard.resolve")
    command(store, old, "manage", "staff", "observer")
    with serve(store, old) as url:
        desk = Browser(url, "operator")
        resolved = desk.json(path(1) + "resolve/", {"version": 2})
        assert resolved["version"] == 3
        check_queue(desk, desk=True)
        schedule(desk, [(EARLY, 1, 0)], desk=True)
    checkpoint = store.state()
    assert len(checkpoint["users"]) == 4 and len(checkpoint["history"]) == PREFIX
    assert checkpoint["costs"] == []
    staff_access(checkpoint, "editors")
    assert len(checkpoint["audit"]) == 6
    pending(checkpoint, RESOLUTIONS[:1])
    return checkpoint


def bridge_install(store, old, bridge, checkpoint):
    # A real decision made after the backup must exist only on the live copy.
    with serve(store, old) as base:
        operator = Browser(base, "operator")
        row = operator.json(path(3) + "prioritize/", {"version": 1})
        assert row["priority"] == "1" and row["version"] == 2
    before = store.state()
    assert before["audit"][:-1] == checkpoint["audit"]
    assert before["events"] == checkpoint["events"] and not before["delivered"]
    command(store, bridge, "manage", "staff", "observer", "orchard.resolve",
            failure=r"--group.*--grant")
    assert store.state() == before
    command(store, bridge, "migrations", "check")
    check(store, bridge)
    assert "0 migration" in command(store, bridge, "migrations", "apply")
    with serve(store, bridge) as base:
        assert Browser(base, "author").json(path(3)) == row
        Browser(base, "peer").json(path(3), status=404)
        desk = Browser(base, "operator")
        check_queue(desk, desk=True)
        schedule(desk, [(EARLY, 1, 1)], desk=True)
        Browser(base, "observer").request(CALENDAR, status=403)
    assert store.state() == before
    return before


def expand(store, bridge, current, before):
    files = store.home / "migrations"
    for old in files.glob("*.json"):
        assert old.read_bytes() == (NEW / old.name).read_bytes()
    shutil.copy2(NEW / f"{THROUGH:06}.json", files)
    command(store, current, "migrations", "check")
    rollout = json.loads(command(store, current, "migrations", "rollout", "--from", str(PREFIX)))
    assert (rollout["from"], rollout["through"]) == (PREFIX, THROUGH)
    assert rollout["allows_old_http"] and [s["stage"] for s in rollout["steps"]] == ["expand"]
    assert rollout["steps"][0]["migration"]["changes"] == [
        {"op": "add_column", "model": "orchard.Ticket", "column": "estimated_cost"}]
    assert rollout["from_checksum"] == digest(files / f"{PREFIX:06}.json") == before["history"][-1][1]
    tip = rollout["through_checksum"]
    assert tip == digest(files / f"{THROUGH:06}.json")
    # A preview describes potential effects. The observed lock below is
    # independent, especially on MySQL where we hold the migration mutex.
    review = json.loads(command(store, current, "migrations", "rollout", "--from", str(PREFIX),
                                "--impact"))
    assert review.pop("engine") == {"sqlite": "sqlite", "pg": "postgres", "mysql": "mysql"}[store.engine]
    impact = review["steps"][0].pop("impact")
    assert review == rollout
    assert "orchard_ticket" in impact["tables"] and impact["engine_steps"] > 0
    expected_risks = {"sqlite": {"sqlite_writer"}, "pg": {"postgres_table_lock"},
                      "mysql": {"mysql_metadata_lock", "mysql_ddl_commit"}}
    assert expected_risks[store.engine].issubset(impact["risks"])
    command(store, current, "migrations", "plan")
    check(store, current, expected=False)
    with store.block_migration() as obstacle:
        # PostgreSQL returns the checked DDL step with SQLSTATE. Other
        # engines surface a storage/lock error before DDL starts.
        expected = (rf"migration {THROUGH}, step 1 failed .*database code 55P03" if store.engine == "pg"
                    else r"unavailable|database is locked|lockbusy|lock_busy|lock is busy|lock timeout")
        command(store, current, "migrations", "apply", failure=expected)
    assert store.state() == before, "blocked migration changed data or history"
    assert "1 migration" in command(store, current, "migrations", "apply")
    assert "0 migration" in command(store, current, "migrations", "apply")
    plan = check(store, current)
    after = store.state()
    assert after["history"][:-1] == before["history"]
    assert after["history"][-1][:2] == (THROUGH, tip)
    assert after["columns"][:-1] == before["columns"]
    assert after["columns"][-1][1] == "estimated_cost"
    assert after["costs"] == [(1, None), (2, None), (3, None)]
    for key in before.keys() - {"history", "columns", "costs"}:
        assert after[key] == before[key], key
    # No direct upgrade of the old service. Opt in to exactly one checked tip.
    command(store, bridge, "migrations", "check", failure=r"schema|migration|column|field")
    command(store, bridge, "run", "--expanded-from", str(PREFIX), "--through", "0" * 64,
            failure=r"checksum|expansion")
    return tip, plan, obstacle, impact


def mixed(store, bridge, current, tip, before):
    with serve(store, bridge, expansion=(PREFIX, tip)) as legacy, serve(store, current) as base:
        older = Browser(legacy, "author")
        old_staff = Browser(legacy, "operator")
        owner, peer, desk, observer = (Browser(base, user) for user in PASSWORDS)
        Browser(base).request(SCHEDULE, status=401)
        Browser(base).request(COSTS, status=401)
        for unprivileged in (owner, peer, observer):
            unprivileged.request(COSTS, status=403)
            unprivileged.request(COST_EXPORT, status=403)
        observer.request(CALENDAR, status=403)
        observer.request(DOWNLOAD, status=403)
        schedule(observer, [])
        assert owner.json(LOG)["items"][0]["body"] == "Inbox"
        assert owner.json(NOTES)["items"][0]["content"] == "Bring keys"
        assert peer.json(LOG)["items"] == peer.json(NOTES)["items"] == []
        assert owner.json(VISITS + "3/") == older.json(VISITS + "3/")
        assert owner.json(VISITS + "3/")["follow_up"] == EARLY
        assert owner.json(ASSETS + "3/")["asset_tag"] == "GATE-004"
        cost_report(desk, {1: None, 2: None, 3: None})

        # The old executable can insert after expansion. The new column stays NULL.
        four = older.json(TICKETS, repair("Intercom"), 201)
        assert four["id"] == "4" and four == owner.json(path(4))
        assert owner.json(VISITS + "4/")["follow_up"] is None
        assert store.state()["costs"][-1] == (4, None)
        prior = store.state()
        invalid = owner.json(TICKETS, {**repair("Invalid date"), "follow_up": "2031-02-29"}, 422)
        assert "follow_up" in json.dumps(invalid)
        for value in ("0.001", "10000000000.00", "-1.50", 7):
            invalid = owner.json(TICKETS, {**repair("Bad estimate"), "estimated_cost": value}, 422)
            assert "estimated_cost" in json.dumps(invalid)
        assert store.state() == prior, "invalid intake changed data or audit"
        five = owner.json(TICKETS, {**repair("Visitor gate"), "asset_tag": " pr-209 ",
                                   "follow_up": LATE, "estimated_cost": QUOTE}, 201)
        intake_request = owner.request_id
        assert five["id"] == "5" and five.keys() == four.keys()
        assert {"follow_up", "asset_tag", "estimated_cost"}.isdisjoint(five)
        assert five == older.json(path(5))
        assert owner.json(ASSETS + "5/")["asset_tag"] == "PR-209"
        assert owner.json(VISITS + "5/")["follow_up"] == LATE
        peer.json(VISITS + "5/", status=404)
        owner.json(path(5) + "resolve/", {"version": 1}, 403)
        owner.json(path(5), {"version": 1, "estimated_cost": "10.00"}, 403, "PATCH")
        # An old edit and an old action must leave the new writer's estimate intact.
        changed = older.json(path(5), {"version": 1, "location": "Lobby"}, method="PATCH")
        assert changed["version"] == 2
        owner.json(path(5), {"version": 1, "location": "Stale"}, 409, "PATCH")
        urgent = old_staff.json(path(5) + "prioritize/", {"version": 2})
        priority_request = old_staff.request_id
        assert urgent["version"] == 3 and urgent["priority"] == "1"
        visit = owner.json(VISITS + "5/")
        assert visit["location"] == "Lobby" and visit["follow_up"] == LATE
        assert visit == older.json(VISITS + "5/")
        assert store.state()["costs"][-1] == (5, QUOTE)
        edit = owner.request("/repairs/5/edit/")
        assert 'name="follow_up"' not in edit and 'name="estimated_cost"' not in edit
        assert QUOTE not in edit and QUOTE not in owner.request("/repairs/5/")
        owner.request(COSTS, status=403)

        form = peer.request("/repairs/new/?lang=ko")
        assert 'name="follow_up"' in form and "희망 방문일" in form
        assert 'name="estimated_cost"' in form and "예상 수리비" in form
        peer.request("/repairs/new/", {**repair("Pump"), "follow_up": LATE, "estimated_cost": "0"},
                     status=303, form=True)
        assert peer.json(VISITS + "6/")["follow_up"] == LATE
        seven = owner.json(TICKETS, {**repair("Security light"), "follow_up": EARLY,
                                     "estimated_cost": None}, 201)
        assert seven["id"] == "7"
        assert [r["id"] for r in desk.json(VISITS + "?follow_up=" + LATE)["items"]] == ["6", "5"]
        assert [r["id"] for r in owner.json(VISITS + "?follow_up=" + LATE)["items"]] == ["5"]
        intake = desk.request("/admin/repairs/add/?lang=en")
        assert intake.index("Repair request") < intake.index("Equipment and visit")
        assert 'type="date" id="field-follow_up"' in intake
        assert 'type="text" id="field-asset_tag"' in intake
        assert 'type="text" id="field-estimated_cost"' in intake
        assert "Visitor gate" in desk.request("/admin/repair-visits/")
        assert "Visitor gate" in desk.request(COST_DESK)
        history = desk.request("/admin/repairs/5/history/?lang=en")
        assert "operator" in history and QUOTE not in history
        schedule(owner, [(EARLY, 2, 1), (LATE, 1, 1)])
        schedule(peer, [(LATE, 1, 0)])
        schedule(desk, [(EARLY, 2, 1), (LATE, 2, 1)], desk=True)
        resolved = desk.json(path(6) + "resolve/", {"version": 1})
        resolution_request = desk.request_id
        assert resolved["version"] == 2 and resolved == old_staff.json(path(6))
        peer.json(path(6), {"version": 2, "location": "Closed"}, 403, "PATCH")
        schedule(peer, [])
        schedule(desk, [(EARLY, 2, 1), (LATE, 1, 1)], desk=True)
        assert old_staff.json(SCHEDULE) == desk.json(SCHEDULE)
        expected = {1: None, 2: None, 3: None, 4: None, 5: QUOTE, 6: "0.00", 7: None}
        cost_report(desk, expected)
        for actor in (owner, peer, observer, older):
            check_queue(actor)
        check_queue(desk, desk=True)
        check_queue(old_staff, desk=True)
        assert desk.json(SUMMARY) == old_staff.json(SUMMARY)
        # Both processes stay up through a worker polling interval.
        time.sleep(2.25)
        held = store.state()
        pending(held, RESOLUTIONS)
        assert held["events"][:1] == before["events"]
    store.audit(intake_request, "author", 5, "create", 1,
                ["owner", "subject", "location", "details", "asset_tag", "follow_up", "estimated_cost"])
    store.audit(priority_request, "operator", 5, "orchard.prioritize", 3, ["priority"])
    store.audit(resolution_request, "operator", 6, "orchard.resolve", 2, ["status"])
    assert held["audit"][:len(before["audit"])] == before["audit"]
    assert len(held["audit"]) == len(before["audit"]) + 7
    assert len(held["tickets"]) == 7
    assert all(held[key] == before[key] for key in
               ("notes", "module", "users", "members", "permissions", "account_changes"))
    assert [n for n, visit in held["visits"] if visit is not None] == [3, 5, 6, 7]
    assert held["visits"][:3] == before["visits"]
    assert dict(held["costs"]) == expected
    return held


def resume(store, current, held):
    # Deliberately resume only the upgraded database. No external sink exists.
    assert "2 notification" in command(store, current, "jobs")
    after = store.state()
    # Only delivery timestamps should change. The receipt IDs must identify
    # the same two resolutions and include no unrelated event or duplicate.
    assert [row[:-1] for row in after["events"]] == [row[:-1] for row in held["events"]]
    assert all(row[-1] is not None for row in after["events"])
    assert [event for event, _ in after["delivered"]] == [row[0] for row in held["events"]]
    assert all(time_sent is not None for _, time_sent in after["delivered"])
    assert "0 notification" in command(store, current, "jobs")
    assert store.state() == after
    for key in held.keys() - {"events", "delivered"}:
        assert held[key] == after[key], key
    with serve(store, current, workers=True) as base:
        operator = Browser(base, "operator")
        schedule(operator, [(EARLY, 2, 1), (LATE, 1, 1)], desk=True)
        cost_report(operator, dict(held["costs"]))
        assert operator.json(path(5))["version"] == 3
        time.sleep(2.25)
    assert store.state() == after
    return after


def reinstall(fresh, current, upgraded, plan):
    prepare(fresh, NEW, current)
    assert f"{THROUGH} migration" in command(fresh, current, "migrations", "apply")
    assert "0 migration" in command(fresh, current, "migrations", "apply")
    assert check(fresh, current) == plan
    empty = fresh.state()
    assert not empty["users"] and not empty["tickets"] and not empty["audit"]
    assert empty["columns"] == upgraded["columns"]
    # Compare complete migration identity except for the time of installation.
    assert [row[:-1] for row in empty["history"]] == [row[:-1] for row in upgraded["history"]]
    with serve(fresh, current) as base:
        member = Browser(base, "author", signup=True)
        Browser(base, "operator", signup=True).request(COSTS, status=403)
        Browser(base, "observer", signup=True).request(COSTS, status=403)
        schedule(member, [])
        item = member.json(TICKETS, {**repair("New pump"), "follow_up": EARLY,
                                     "estimated_cost": "25.3"}, 201)
        assert item["id"] == "1" and "follow_up" not in item and "estimated_cost" not in item
        assert member.json(VISITS + "1/")["follow_up"] == EARLY
        schedule(member, [(EARLY, 1, 0)])
    command(fresh, current, "manage", "staff", "observer")
    command(fresh, current, "manage", "staff", "operator", "--group", "repair_desk",
            "--grant", "orchard.resolve")
    enabled = fresh.state()
    staff_access(enabled, "repair_desk")
    assert enabled["costs"] == [(1, "25.30")] and not enabled["events"]
    with serve(fresh, current) as base:
        Browser(base, "observer").request(COSTS, status=403)
        cost_report(Browser(base, "operator"), {1: "25.30"})
    assert fresh.state() == enabled


def restore(reset, old, backup, checkpoint):
    prepare(reset, OLD, old)
    reset.restore(backup)
    assert reset.state() == checkpoint
    check(reset, old)
    with serve(reset, old) as base:
        owner = Browser(base, "author")
        assert owner.json(path(1))["status"] == "resolved"
        assert owner.json(path(3))["priority"] == "2"  # before the later decision
        assert owner.json(ASSETS + "3/")["asset_tag"] == "GATE-004"
        assert owner.json(VISITS + "3/")["follow_up"] == EARLY
        owner.json(path(4), status=404)
        assert owner.json(LOG)["items"][0]["body"] == "Inbox"
        assert owner.json(NOTES)["items"][0]["content"] == "Bring keys"
        Browser(base, "peer").json(path(3), status=404)
        operator = Browser(base, "operator")
        assert "operator" in operator.request("/admin/repairs/1/history/")
        check_queue(operator, desk=True)
        schedule(operator, [(EARLY, 1, 0)], desk=True)
        Browser(base, "observer").request(CALENDAR, status=403)
        time.sleep(2.25)
        assert reset.state() == checkpoint, "restored workers must remain paused"
        # Reading restored rows cannot detect a broken sequence or AUTO_INCREMENT.
        # Append only on this disposable copy, after verifying the recovery point.
        data = repair("Post-restore check")
        created = owner.json(TICKETS, data, 201)
        request_id = owner.request_id
        key = int(created["id"])
        assert key > checkpoint["tickets"][-1][0]
        assert owner.json(path(key)) == created
    written = reset.state()
    author = next(row[0] for row in checkpoint["users"] if row[1] == "author")
    expected = (key, author, data["subject"], data["location"], data["details"], "open", 2, 1, None)
    assert written["tickets"] == checkpoint["tickets"] + [expected]
    assert written["visits"] == checkpoint["visits"] + [(key, None)]
    assert written["audit"][:-1] == checkpoint["audit"]
    assert written["audit"][-1][0] > checkpoint["audit"][-1][0]
    reset.audit(request_id, "author", key, "create", 1, ["owner", "subject", "location", "details"])
    for field in checkpoint.keys() - {"tickets", "visits", "audit"}:
        assert written[field] == checkpoint[field], field
    return {"tickets": len(written["tickets"]), "audit": len(written["audit"]),
            "new_ticket_and_audit_keys": True, "request_matched": True,
            "pending": len(written["events"]), "delivered": len(written["delivered"])}


def run(args, scratch):
    old, bridge, current = args.binaries
    engine, checkout = args.engine, args.checkout
    with instance(scratch, "live", engine, checkout) as live:
        prepare(live, OLD, old)
        # P50 and the candidate can read the original history. Only the latter
        # exposes registration diagnostics and requires explicit groups.
        for binary in (old, bridge):
            baseline = json.loads(command(live, binary, "migrations", "rollout",
                                          "--from", str(PREFIX)))
            assert baseline["through"] == PREFIX and not baseline["steps"]
        for binary in (bridge, current):
            access = json.loads(command(live, binary, "schema", "access"))["orchard.Ticket"]
            assert not access["direct"] and access["mounted"] and access["audit_required"]
            registered = {"orchard.tickets", "orchard.assets", "orchard.visits"}
            if binary == current:
                registered.add("orchard.costs")
            assert set(access["reports"]) == registered
        contracts = compare_contracts(live, args.binaries)
        print("1/5 Existing operation IDs and response contracts match.", flush=True)
        checkpoint = seed(live, old)
        db_version = live.version()
        backup = live.backup()
        before = bridge_install(live, old, bridge, checkpoint)
        print("2/5 Established a separate recovery point with one pending notification.", flush=True)
        tip, plan, obstacle, impact = expand(live, bridge, current, before)
        print("3/5 Blocked apply preserved history. Retry applied one nullable addition.", flush=True)
        held = mixed(live, bridge, current, tip, before)
        upgraded = resume(live, current, held)
        print("4/5 Old and new writers, scoped reports, audit and isolated delivery match.", flush=True)
        with instance(scratch, "fresh", engine, checkout) as fresh:
            assert fresh.home != live.home and (not live.account or fresh.account[1] != live.account[1])
            reinstall(fresh, current, upgraded, plan)
        with instance(scratch, "restore", engine, checkout) as reset:
            assert reset.home != live.home and (not live.account or reset.account[1] != live.account[1])
            restored_write = restore(reset, old, backup, checkpoint)
            del backup
        assert live.state() == upgraded
        print("5/5 Fresh schema, restore and isolated write verified, original unchanged.", flush=True)
    assert fingerprints(args.binaries) == args.hashes, "an executable changed during rehearsal"
    return {
        "engine": engine, "version": db_version,
        "binary_sha256": args.hashes,
        "operations": contracts,
        "planned_impact": {key: impact[key] for key in ("tables", "risks", "engine_steps")},
        "migrations": {"before": PREFIX, "after": THROUGH, "through_checksum": tip,
                       "blocked_by": obstacle, "unchanged_on_failure": True,
                       "retry_applied": 1, "reapply": 0, "wrong_checksum_refused": True,
                       "fresh_history_and_constraints_match": True},
        "records": {"before": len(before["tickets"]), "after": len(upgraded["tickets"]),
                    "accounts_preserved": len(before["users"]), "permissions_preserved": True,
                    "old_insert_null": True, "old_edit_preserved_estimate": True,
                    "visits": sum(day is not None for _, day in held["visits"]),
                    "costs": sum(cost is not None for _, cost in held["costs"]),
                    "cost_storage": {"sqlite": "INTEGER cents", "pg": "NUMERIC(12,2)",
                                     "mysql": "DECIMAL(12,2)"}[engine]},
        "audit": {"backup": len(checkpoint["audit"]), "before": len(before["audit"]),
                  "after": len(upgraded["audit"]), "old_and_new_request_ids_matched": True},
        "notifications": {"held": len(held["events"]), "during_overlap": len(held["delivered"]),
                          "after_resume": len(upgraded["delivered"]), "repeated_delivery": 0},
        "delivery_identity": [{"resource": row[1], "ticket": row[2], "action": row[3],
                               "version": row[4]} for row in upgraded["events"]],
        "restore": {"separate_database": True, "original_executable": True,
                    "tickets": len(checkpoint["tickets"]), "pending": len(checkpoint["events"]),
                    "delivered": len(checkpoint["delivered"]), "later_decision_absent": True,
                    "upgraded_source_unchanged": True},
        "restored_write": restored_write,
        "checks": ["old_and_bridge_contracts", "old_asset_normalization", "localized_html",
                   "closed_repair_responses", "owner_isolation", "staff_permissions",
                   "typed_daily_schedule", "admin_export", "optimistic_locking",
                   "explicit_group_grant", "legacy_grants_preserved", "restricted_cost_pages",
                   "missing_zero_and_fractional_estimates", "invalid_intake_rolled_back",
                   "restart_after_delivery", "readiness", "graceful_shutdown"],
    }


def main():
    if not __debug__:
        raise SystemExit("Run Python without -O so every check executes.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("engine", choices=["sqlite", "pg", "mysql"])
    parser.add_argument("--checkout", type=Path, help="trusted checkout owning the running local DB helper")
    parser.add_argument("--old-bin", type=Path, required=True, help="original Orchard 0.4 with P50")
    parser.add_argument("--bridge-bin", type=Path, required=True, help="unchanged Orchard 0.4 rebuilt with the candidate")
    parser.add_argument("--new-bin", type=Path, required=True, help="Orchard 0.5 with the candidate")
    parser.add_argument("--report", type=Path, help="new JSON result file")
    args = parser.parse_args()
    if args.engine != "sqlite":
        if args.checkout is None or not (args.checkout / "db").is_file():
            parser.error("server tests require --checkout pointing to the trusted local DB workspace")
        args.checkout = args.checkout.resolve(strict=True)
    args.binaries = [x.resolve(strict=True) for x in (args.old_bin, args.bridge_bin, args.new_bin)]
    args.hashes = fingerprints(args.binaries)
    if len(set(args.hashes.values())) != 3:
        parser.error("preserve three distinct executables")
    if args.report and (args.report.exists() or args.report.is_symlink()):
        parser.error("choose a fresh output file")
    for folder, count in [(OLD, PREFIX), (NEW, THROUGH)]:
        if sorted(p.name for p in folder.glob("*.json")) != [f"{i:06}.json" for i in range(1, count+1)]:
            parser.error("expected the five legacy files and a generated sixth migration")
    for legacy in OLD.glob("*.json"):
        if legacy.read_bytes() != (NEW / legacy.name).read_bytes():
            parser.error(f"historical migration changed: {legacy.name}")
    with tempfile.TemporaryDirectory(prefix="orchard-") as tmp:
        result = run(args, Path(tmp).resolve())
    output = json.dumps(result, indent=2)
    if args.report:
        with args.report.open("x", encoding="utf-8") as stream:
            stream.write(output + "\n")
    print(output)


if __name__ == "__main__":
    os.umask(0o077)
    main()
