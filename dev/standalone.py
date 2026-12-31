"""Build real standalone applications from the CLI outside the workspace."""
import argparse
import hashlib
import json
import os
import re
from pathlib import Path
import runpy
import subprocess as sp
import tarfile
import tempfile
import time
import tomllib

from orchard.client import Browser, NOTES, command, serve
from orchard.stores import Store

ROOT = Path(__file__).resolve().parents[1]


def generate(cli, home, args, env):
    sp.run([cli, *args], cwd=home, env=env, check=True, stdout=sp.DEVNULL)
    # Re-running must not replace the new project's source.
    path = home / args[1] / "Cargo.toml"
    original = path.read_bytes()
    again = sp.run([cli, *args], cwd=home, env=env, capture_output=True)
    assert again.returncode > 0 and original == path.read_bytes()


def build(app, env, features=(), *, starter_test=False):
    started = time.monotonic()
    # Cargo builds the application binary alongside an integration test.
    # Select both executables from this one invocation, including for Git
    # and bundled sources that use the same template with different paths.
    action = ["test", "--test", "ownership", "--no-run"] if starter_test else ["build"]
    output = sp.check_output(["cargo", *action, "--locked", "--message-format=json-render-diagnostics",
                              *features], cwd=app, env=env, text=True)
    artifacts = [json.loads(row) for row in output.splitlines()]
    assert artifacts[-1] == {"reason": "build-finished", "success": True}
    artifacts = [msg for msg in artifacts if msg["reason"] == "compiler-artifact"]

    def executable(kind, name):
        [path] = [Path(msg["executable"]) for msg in artifacts if msg.get("executable")
                  and kind in msg["target"]["kind"] and msg["target"]["name"] == name]
        assert path.is_file() and os.access(path, os.X_OK), (kind, name)
        return path

    binary = executable("bin", app.name)
    reused = sum(1 for msg in artifacts if msg["fresh"])
    report = dict(seconds=round(time.monotonic()-started, 3), built=len(artifacts)-reused,
                  reused=reused, sha256=hashlib.sha256(binary.read_bytes()).hexdigest())
    if starter_test:
        test = executable("test", "ownership")
        result = sp.run([test], cwd=app, env=env, text=True, stdout=sp.PIPE, stderr=sp.STDOUT)
        assert not result.returncode and re.search(r"test result: ok\. [1-9]\d* passed", result.stdout), result.stdout
        report["ownership_test"] = "passed"
    return binary, report


def exercise(store, binary, *, html=False, visits=False):
    paths = json.loads(command(store, binary, "describe"))["paths"]
    assert NOTES in paths and ("/api/visits/" in paths) == visits
    command(store, binary, "migrations", "make")
    for number in (1, 0):
        assert f"Applied {number} migration" in command(store, binary, "migrations", "apply")
    report = json.loads(command(store, binary, "check", "--database", "--format", "json"))
    assert report["ok"] and report["database"] == "passed"
    with serve(store, binary, probes=False) as url:
        owner = Browser(url, "author", True)
        peer = Browser(url, "peer", True)
        row = owner.json(NOTES, {"title": "Inventory", "content": "old"}, 201)
        detail = NOTES + str(row["id"]) + "/"
        peer.request(detail, status=404)
        change = {"content": "updated", "version": row["version"]}
        saved = owner.json(detail, change, method="PATCH")
        assert saved["version"] == row["version"]+1
        owner.request(detail, change, 409, method="PATCH")
        if html:
            assert "Inventory" in owner.request("/notes/")
        else:
            owner.request("/notes/", status=404)
        if visits:
            entry = owner.json("/api/visits/", {"title": "Inspection"}, 201)
            peer.request("/api/visits/" + str(entry["id"]) + "/", status=404)
    with serve(store, binary, probes=False) as url:
        owner = Browser(url, "author")
        assert owner.json(detail) == saved
        assert owner.json(NOTES + "?q=Inventory")["items"] == [saved]
    return dict(paths=len(paths), html=html, module=visits, migrated=[1, 0], created=201,
                forbidden_detail=404, stale=409, restart=True, graceful_shutdown=True)


def source_kind(app, revision):
    packages = tomllib.loads((app / "Cargo.lock").read_text())["package"]
    for package in ("nuages", "nuages-derive"):
        [entry] = [p for p in packages if p["name"] == package]
        if revision:
            assert entry["source"].startswith("git+") and entry["source"].endswith("#"+revision)
        else:
            assert "source" not in entry


def environment(work):
    env = {k: v for k, v in os.environ.items()
           if k not in ("DATABASE_URL", "NUAGES_SOURCE", "NUAGES_BIND", "NUAGES_ORIGIN")}
    return dict(env, CARGO_TARGET_DIR=str(work/"target"), CARGO_INCREMENTAL="0",
                CARGO_PROFILE_DEV_DEBUG="0")


def drivers(work, cli):
    # Reuse the running candidate servers. Each test owns an isolated DB and
    # account, and uses neither the operator's URL nor the SQLite feature.
    helper = runpy.run_path(str(ROOT / "db"))
    env = dict(environment(work), NUAGES_SOURCE=str(ROOT))
    generate(cli, work, ["new", "service", "--template", "api"], env)
    app = work/"service"
    sp.run(["cargo", "generate-lockfile"], cwd=app, env=env, check=True)
    source_kind(app, None)
    for server, feature in (("pg", "postgres"), ("mysql", "mysql")):
        flags = ["--no-default-features", "--features", feature]
        binary, costs = build(app, env, flags)
        tree = sp.check_output(["cargo", "tree", "--locked", "--prefix", "none",
                                "--format", "{p} {f}", *flags], cwd=app, env=env, text=True)
        for driver in ("sqlite", "mysql", "postgres"):
            assert any(line.startswith(f"sqlx-{driver} v") for line in tree.splitlines()) == (driver == feature)
        project = work / feature
        project.mkdir()
        with helper["isolated"](helper["ALIASES"][server]) as account:
            result = exercise(Store(project, server, account), binary)
        print("Independent driver", feature, json.dumps(dict(result, build=costs)), flush=True)


def lantern(store, binary):
    """Follow the published tutorial as a real, separately installed app."""
    paths = json.loads(command(store, binary, "describe"))["paths"]
    assert NOTES not in paths
    schema = paths["/api/questions/"]["post"]["requestBody"]["content"]["application/json"]["schema"]
    assert set(schema["required"]) == {"topic_id", "subject", "body"}
    command(store, binary, "migrations", "make")
    command(store, binary, "migrations", "check")
    assert "Applied 1 migration" in command(store, binary, "migrations", "apply")
    command(store, binary, "check", "--database")
    with serve(store, binary, probes=False) as base:
        for name in ("author", "operator", "peer"):
            Browser(base, name, True)
    command(store, binary, "manage", "staff", "operator")
    for model, grants in (("desk.Topic", "view,add"), ("desk.Question", "view,change")):
        command(store, binary, "manage", "rights", "operator", model, grants)
    with serve(store, binary, probes=False) as base:
        desk, owner, peer = [Browser(base, name) for name in ("operator", "author", "peer")]
        topic = desk.json("/api/topics/", {"name": "Lighting"}, 201)
        assert "Lighting" in owner.request("/questions/new/")
        data = {"topic_id": topic["id"], "subject": "Light", "body": "Which socket fits?"}
        created = owner.json("/api/questions/", data, 201)
        assert created["topic"] == {"id": topic["id"], "name": "Lighting"}
        path = f'/api/questions/{created["id"]}/'
        peer.request(path, status=404)
        patch = {"subject": "Revised", "version": 1}
        saved = desk.json(path, patch, method="PATCH")
        assert saved["version"] == 2
        owner.request(path, patch, 409, "PATCH")
        desk.request("/admin/questions/add/", status=403)
        history = desk.request(f'/admin/questions/{created["id"]}/history/')
        for action, user in (("create", owner), ("edit", desk)):
            event = history.split(f'<li data-action="{action}">', 1)[1].split("</li>", 1)[0]
            assert f'<bdi>#{user.identity["id"]}</bdi>' in event
    for n in (1, 0):
        assert f"{n} notification" in command(store, binary, "jobs")
    with serve(store, binary, probes=False) as base:
        owner.resume(base)
        assert owner.json(path) == saved
    return dict(paths=len(paths), stale=409, private=404, delivered=1, restarted=True)


def install(work, bundle):
    revision = sp.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    assert json.loads((bundle / "source.json").read_text())["git"] == revision
    for line in (bundle/"SHA256SUMS").read_text().splitlines():
        digest, name = line.split()
        assert Path(name).name == name and hashlib.sha256((bundle/name).read_bytes()).hexdigest() == digest
    [archive] = bundle.glob("*-source.tar.gz")
    [package] = bundle.glob("nuages-cli-*.crate")
    for path in (archive, package):
        with tarfile.open(path, "r:gz") as data:
            data.extractall(work, filter="data")
    source = work / archive.name.removesuffix("-source.tar.gz")
    env = environment(work)
    tools = work/"tools"
    sp.run(["cargo", "install", "--locked", "--debug", "--path", work / package.stem,
            "--root", tools], cwd=work, env=env, check=True)
    cli = tools/"bin/nuages"
    for kind in ("minimal", "lantern", "api", "board"):
        git = kind == "api"
        selection = ["--rev", revision] if git else []
        selected = env if git else dict(env, NUAGES_SOURCE=str(source))
        template = "minimal" if kind == "lantern" else kind
        generate(cli, work, ["new", kind, "--template", template, *selection], selected)
        app = work/kind
        if kind == "lantern":
            for file in ("src/lib.rs", "src/models.rs", "src/admin.rs", "src/desk.rs", "tests/ownership.rs"):
                (app / file).write_bytes((ROOT / "dev/lantern" / file).read_bytes())
        if git:
            generate(cli, work, ["new-module", "visits", *selection], selected)
            manifest = app/"Cargo.toml"
            manifest.write_text(manifest.read_text().replace(
                "[dependencies]", '[dependencies]\nvisits = { path = "../visits", default-features = false }'))
            (app/"src/main.rs").write_text(
                'fn main() -> nuages::Result<()> { notes_app::app().module("visits", visits::install).run() }\n')
        sp.run(["cargo", "generate-lockfile"], cwd=app, env=env, check=True)
        source_kind(app, revision if git else None)
        binary, costs = build(app, env, starter_test=True)
        store = Store(app, "sqlite")
        if kind == "board":
            paths = json.loads(command(store, binary, "describe"))["paths"]
            assert "/api/articles/" in paths
            result = dict(paths=len(paths))
        elif kind == "lantern":
            result = lantern(store, binary)
        else:
            result = exercise(store, binary, html=not git, visits=git)
        result.update(template=kind, source="git" if git else "bundle", revision=revision,
                      duplicate_refused=True, build=costs)
        print("Independent install", json.dumps(result), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    scope = parser.add_mutually_exclusive_group(required=True)
    scope.add_argument("--bundle", type=Path, help="output of dev/package at this revision")
    scope.add_argument("--drivers", type=Path, help="workspace-built CLI and existing candidate servers")
    args = parser.parse_args()
    if not __debug__:
        raise SystemExit("Run with Python assertions enabled.")
    with tempfile.TemporaryDirectory(prefix="nuages-apps-") as tmp:
        work = Path(tmp).resolve()
        if args.bundle:
            install(work, args.bundle.resolve())
        else:
            drivers(work, args.drivers.resolve())


if __name__ == "__main__":
    os.umask(0o077)
    main()
