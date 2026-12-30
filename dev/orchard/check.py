#!/usr/bin/env python3
"""Run pinned Orchard applications, compatible readers and independent upgrades."""
import argparse
from contextlib import contextmanager
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
BASE = "4244ba81652acfc84429de2ea001197af87b52d3"
PREVIOUS = "0739850f6add23b4ef46013508f06d4286f271b8"
P66 = "fb9386c329134f5552d056664216dbf681c9c240"
READER = "9c9153b02291991332e3dd732f13cf18a1af4992"

# Rebuild the historical runtimes separately, then build the candidate once
# for the bridge. Only the two application targets change after that.
HISTORICAL = {"v0.4": 4, "installed": 5, "p66": 6, "reader": 6}
CANDIDATE = {"bridge": 4, "v0.5": 5, "v0.6": 6, "v0.7": 7}
STAGES = {**HISTORICAL, **CANDIDATE}
SHARED = {"nuages", "nuages_derive", "requests_log"}


def extract(repo, revision, dest):
    # Export committed files only. This also excludes local service state.
    data = subprocess.check_output(["git", "archive", "--format=tar", revision], cwd=repo)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(dest, filter="data")


def overlay(case, destination, minor):
    for version in range(4, minor + 1):
        shutil.copytree(case / f"v0.{version}", destination, dirs_exist_ok=True)
    for file in ("Cargo.toml", "Cargo.lock"):
        path = destination / "orchard" / file
        text = path.read_text()
        old = 'name = "orchard"\nversion = "0.4.0"' if file == "Cargo.lock" else 'version = "0.4.0"'
        if text.count(old) != 1:
            raise SystemExit("Review the previous Orchard package identifier before continuing.")
        path.write_text(text.replace(old, old.replace("0.4.0", f"0.{minor}.0")))


def reader_lock(app):
    """Wire up the now direct dependency already pinned transitively. Never run cargo update."""
    path = app / "Cargo.lock"
    text = path.read_text()
    start = text.index('name = "nuages"\n')
    end = text.index('[[package]]', start)
    package = text[start:end]
    if ('name = "ring"\nversion = "0.17.14"' not in text or
            package.count(' "rustix",') != 1 or ' "ring",' in package):
        raise SystemExit("Review the Orchard reader lockfile delta before continuing.")
    path.write_text(text[:start] + package.replace(' "rustix",', ' "ring",\n "rustix",') + text[end:])


def contents(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def current_calls(files):
    """Expected bridge tree after the public query API migration only.

    Operate on an in-memory copy of the pinned inputs. Do not edit either
    project or disregard other changes to these same Rust source files.
    """
    changes = {
        "lib.rs": [(".order_by(Note::ID.desc())", ".order_by(|row| row.id)")],
        "tickets.rs": [
            (".order_by(Ticket::ID.desc())", ".order_by(|row| row.id)"),
            ('.filter_with(|t| t.status.eq("open".into()))', '.filter(|t| t.status.eq("open"))'),
        ],
        "tickets/costs.rs": [
            (".order_by(Ticket::ID.desc())", ".order_by(|row| row.id)"),
            ("estimates(mut tickets:", "estimates(tickets:"),
            ("tickets.page_as::<Estimate>(page)", "tickets.select::<Estimate>().page(page)"),
        ],
        "tickets/queue.rs": [
            ("queue_totals(mut tickets:", "queue_totals(tickets:"),
            (".grouped_with(|t| ((t.status, t.priority), (t.id.count(), t.asset_tag.count())))",
             """.group_by(|t| (t.status, t.priority))
        .annotate(|t| (t.id.count(), t.asset_tag.count()))
        .all()"""),
        ],
        "tickets/visits.rs": [
            (".order_by(Ticket::ID.desc())", ".order_by(|row| row.id)"),
            ('.filter_with(|t| t.status.eq("open".into()) &', '.filter(|t| t.status.eq("open") &'),
            (".filter_with(|t| t.follow_up", ".filter(|t| t.follow_up"),
            (""".grouped_page_with(page, |t| {
            (
                t.follow_up,
                (t.id.count(), t.id.count().filter(t.priority.eq(1))),
            )
        })""",
             """.group_by(|t| t.follow_up)
        .annotate(|t| (t.id.count(), t.id.count().filter(t.priority.eq(1))))
        .page(page)"""),
        ],
        "supplies.rs": [
            (".aggregate((Reservation::ID.count(), Reservation::QUANTITY.sum()))",
             ".aggregate(|r| (r.id.count(), r.quantity.sum()))"),
        ],
    }
    expected = files.copy()
    for source, replacements in changes.items():
        path = Path("src") / source
        if path in files:
            for previous, current in replacements:
                expected[path] = expected[path].replace(previous.encode(), current.encode())
    return expected


def compare_sources(original, current, stage):
    expected = original if stage == "reader" else current_calls(original)
    changed = sorted(str(p) for p in expected.keys() | current.keys()
                     if expected.get(p) != current.get(p))
    if changed:
        raise SystemExit(f"Unexpected source delta in {stage}: {', '.join(changed)}")


def materialize(work, source, previous, p58, history):
    """Pin each installed source independently and reuse a single candidate runtime."""
    for repo, rev, stage in ((previous, BASE, "v0.4"), (p58, PREVIOUS, "installed"),
                             (history, P66, "p66"), (history, READER, "reader"),
                             (ROOT, source, "candidate")):
        extract(repo, rev, work / stage / "nuages")
    released = work / "installed/nuages/dev/orchard"
    pinned = work / "p66/nuages/dev/orchard"
    case = work / "candidate/nuages/dev/orchard"
    for path in case.glob("*.py"):
        shutil.copyfile(path, work / path.name)
    overlays = {4: released, 5: released, 6: pinned}
    for stage, minor in STAGES.items():
        overlay(case if stage in CANDIDATE else overlays[minor], work / stage, minor)

    # Before adapting the direct ring edge in the temporary lockfiles, compare
    # whole apps, including files present on only one side of an upgrade.
    for original, stage in (("v0.4", "bridge"), ("installed", "v0.5"),
                            ("p66", "reader"), ("p66", "v0.6")):
        compare_sources(contents(work / original / "orchard"), contents(work / stage / "orchard"), stage)
    for stage in ("reader", *CANDIDATE):
        reader_lock(work / stage / "orchard")

    # A symlink per workspace still gives Cargo different path package IDs.
    # Share this module only after checking all its source and manifest bytes.
    shared = work / "candidate/requests-log"
    shutil.copytree(work / "bridge/requests-log", shared)
    module = contents(shared)
    for stage in CANDIDATE:
        if contents(work / stage / "requests-log") != module:
            raise SystemExit(f"Review requests-log changes before sharing the module in {stage}")


@contextmanager
def build_input(work, stage):
    original = work / stage / "orchard"
    if stage in HISTORICAL:
        yield original
        return
    # Keep every dependency and workspace path stable. Start with a fresh
    # application tree so deleted files cannot leak between overlays. The
    # installed projects and the copies used by the DB rehearsals stay put.
    app = work / "candidate/orchard"
    shutil.copytree(original, app)
    try:
        yield app
    finally:
        shutil.rmtree(app)


def artifacts(results, app, stage, shared):
    """Check actual Cargo identities and freshness before saving the executable."""
    manifests = {
        "orchard": app / "Cargo.toml",
        "notes_app": app / "Cargo.toml",
        "requests_log": app.parent / "requests-log/Cargo.toml",
        "nuages": app.parent / "nuages/crates/nuages/Cargo.toml",
        "nuages_derive": app.parent / "nuages/crates/nuages-derive/Cargo.toml",
    }
    local = {}
    built = fresh = 0
    for line in results.splitlines():
        msg = json.loads(line)
        if msg.get("reason") != "compiler-artifact":
            continue
        if msg["fresh"]:
            fresh += 1
        else:
            built += 1
        name = msg["target"]["name"]
        if name in manifests:
            if name in local or Path(msg["manifest_path"]) != manifests[name]:
                raise SystemExit(f"Unexpected or duplicate {name} source in {stage}")
            local[name] = msg
    if local.keys() != manifests.keys():
        raise SystemExit(f"Missing build evidence for {stage}: {sorted(manifests.keys() - local.keys())}")
    version = f"0.{STAGES[stage]}.0"
    for name in ("orchard", "notes_app"):
        if not local[name]["package_id"].endswith((f"#{version}", f"#orchard@{version}")):
            raise SystemExit(f"Unexpected {name} version for {stage}")
    reused = {name for name, msg in local.items() if msg["fresh"]}
    expected = SHARED if stage in CANDIDATE and stage != "bridge" else set()
    if reused != expected:
        raise SystemExit(f"{stage}: expected fresh {sorted(expected)}, got {sorted(reused)}")
    dependencies = {name: (local[name]["package_id"], sorted(local[name]["features"]),
                           sorted(local[name]["filenames"])) for name in SHARED}
    if stage == "bridge":
        shared.update(dependencies)
    elif stage in CANDIDATE and shared != dependencies:
        raise SystemExit(f"Candidate dependency identity changed in {stage}")
    print(f"Orchard {stage}: built={built}, reused={fresh}, app={version}, "
          f"local built={sorted(local.keys() - reused)}, local fresh={sorted(reused)}", flush=True)
    return Path(local["orchard"]["executable"])


def build(work, stage, servers, shared):
    target = work / "build"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_BUILD_BUILD_DIR=str(target),
               CARGO_INCREMENTAL="0", CARGO_PROFILE_DEV_DEBUG="0")
    with build_input(work, stage) as app:
        if stage != "v0.4":
            # Isolate same-version historical packages. Within the candidate
            # builds only remove the previous application artifacts.
            packages = ["-p", "orchard"]
            if stage in HISTORICAL or stage == "bridge":
                packages.extend(["-p", "requests-log", "-p", "nuages", "-p", "nuages-derive"])
            subprocess.run(["cargo", "clean", "--locked", "--profile", "dev", *packages],
                           cwd=app, env=env, check=True)
        command = ["cargo", "build", "--locked", "--message-format=json-render-diagnostics"]
        if servers:
            command.extend(["--features", "postgres,mysql"])
        results = subprocess.check_output(command, cwd=app, env=env, text=True)
        executable = artifacts(results, app, stage, shared)
        if executable != target / "debug/orchard":
            raise SystemExit(f"Unexpected executable location in {stage}")
        binary = work / stage / "service"
        shutil.copy2(executable, binary)
        return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, default=ROOT, help="trusted Git checkout containing P50")
    parser.add_argument("--p58", type=Path, default=ROOT, help="trusted Git checkout containing P58")
    parser.add_argument("--history", type=Path, default=ROOT, help="trusted Git checkout containing P66 and the compatible reader")
    parser.add_argument("--servers", action="store_true", help="include this checkout's private PG and MySQL fixtures")
    args = parser.parse_args()
    if not __debug__:
        parser.error("run without Python optimization")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    print(f"Orchard revisions {BASE}, {PREVIOUS}, {P66}, {READER} to {sha}", flush=True)
    with tempfile.TemporaryDirectory(prefix="nuages-orchard-") as temp:
        root = Path(temp).resolve()
        materialize(root, sha, args.previous, args.p58, args.history)
        shared = {}
        binaries = {stage: build(root, stage, args.servers, shared) for stage in STAGES}
        for engine in (("sqlite", "pg", "mysql") if args.servers else ("sqlite",)):
            subprocess.run([sys.executable, "-B", root / "rehearse.py", engine,
                            "--old-bin", binaries["v0.4"], "--bridge-bin", binaries["bridge"],
                            "--new-bin", binaries["v0.5"], "--checkout", ROOT], cwd=root, check=True)
            subprocess.run([sys.executable, "-B", root / "repairs.py", engine,
                            binaries["installed"], binaries["v0.5"], binaries["v0.6"],
                            "--checkout", ROOT], cwd=root, check=True)
            subprocess.run([sys.executable, "-B", root / "transition.py", engine, ROOT,
                            binaries["p66"], binaries["reader"], binaries["v0.6"], binaries["v0.7"]],
                           cwd=root, check=True)



if __name__ == "__main__":
    os.umask(0o077)
    main()
