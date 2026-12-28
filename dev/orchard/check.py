#!/usr/bin/env python3
"""Run pinned Orchard applications, compatible readers and independent upgrades."""
import argparse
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


def materialize(work, source, previous, p58, history):
    """Pin each installed source independently and reuse a single candidate runtime."""
    for repo, rev, stage in ((previous, BASE, "v0.4"), (p58, PREVIOUS, "installed"),
                             (history, P66, "p66"), (history, READER, "reader"),
                             (ROOT, source, "v0.5")):
        extract(repo, rev, work / stage / "nuages")
    released = work / "installed/nuages/dev/orchard"
    current = work / "v0.5/nuages"
    case = current / "dev/orchard"
    pinned = work / "p66/nuages/dev/orchard"
    for path in case.glob("*.py"):
        shutil.copyfile(path, work / path.name)
    for stage in ("bridge", "v0.6", "v0.7"):
        (work / stage).mkdir()
        (work / stage / "nuages").symlink_to(current, target_is_directory=True)
    for stage, minor in (("v0.4", 4), ("bridge", 4), ("installed", 5), ("v0.5", 5)):
        overlay(released, work / stage, minor)
    for stage in ("p66", "reader", "v0.6"):
        overlay(pinned, work / stage, 6)
    overlay(case, work / "v0.7", 7)
    for stage in ("bridge", "v0.5", "reader", "v0.6", "v0.7"):
        reader_lock(work / stage / "orchard")
    for stage in ("reader", "v0.6"):
        for path in (work / "p66/orchard").rglob("*"):
            if path.is_file() and path.name != "Cargo.lock":
                assert path.read_bytes() == (work / stage / path.relative_to(work / "p66")).read_bytes()


def build(work, stage, servers):
    # One private, sequential target rather than duplicating every dependency
    # tree. Preserve the executable before building another version. Clean
    # package artifacts with identical names/versions, never user caches.
    target = work / "build"
    app = work / stage / "orchard"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_PROFILE_DEV_DEBUG="0")
    env.pop("CARGO_BUILD_BUILD_DIR", None)
    same_runtime = stage in ("v0.5", "v0.6", "v0.7")
    if stage != "v0.4":
        packages = ["-p", "requests-log", "-p", "orchard"]
        if not same_runtime:
            packages.extend(["-p", "nuages", "-p", "nuages-derive"])
        subprocess.run(["cargo", "clean", "--locked", "--profile", "dev", *packages],
                       cwd=app, env=env, check=True)
    command = ["cargo", "build", "--locked", "--message-format=json-render-diagnostics"]
    if servers:
        command.extend(["--features", "postgres,mysql"])
    results = subprocess.check_output(command, cwd=app, env=env, text=True)
    built, fresh = [], []
    for line in results.splitlines():
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact":
            (fresh if msg["fresh"] else built).append(msg["target"]["name"])
    expected = {"requests_log", "orchard", "notes_app"}
    if not same_runtime:
        expected.update(("nuages", "nuages_derive"))
    if not expected.issubset(built):
        raise SystemExit(f"Missing build evidence for {stage}: {expected.difference(built)}")
    print(f"Orchard {stage}: built={len(built)}, reused={len(fresh)}", flush=True)
    binary = work / stage / "service"
    shutil.copy2(target / "debug/orchard", binary)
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
        binaries = {stage: build(root, stage, args.servers)
                    for stage in ("v0.4", "installed", "p66", "reader", "bridge", "v0.5", "v0.6", "v0.7")}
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
