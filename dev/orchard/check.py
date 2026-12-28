#!/usr/bin/env python3
"""Run the P50 and P58 applications, unchanged upgrades and the expanded consumers."""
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


def materialize(work, source, previous, p58):
    """Export the deployed P58 application independently of today's files."""
    extract(previous, BASE, work / "v0.4/nuages")
    extract(p58, PREVIOUS, work / "installed/nuages")
    extract(ROOT, source, work / "v0.5/nuages")
    released = work / "installed/nuages/dev/orchard"
    case = work / "v0.5/nuages/dev/orchard"
    for path in case.glob("*.py"):
        shutil.copyfile(path, work / path.name)
    for stage in ("bridge", "v0.6"):
        (work / stage).mkdir()
        (work / stage / "nuages").symlink_to(work / "v0.5/nuages", target_is_directory=True)
    for stage, minor in (("v0.4", 4), ("bridge", 4), ("installed", 5), ("v0.5", 5)):
        overlay(released, work / stage, minor)
    # Only the new application is allowed to change the installed files.
    overlay(case, work / "v0.6", 6)


def build(work, stage, servers):
    # One private, sequential target rather than duplicating every dependency
    # tree. Preserve the executable before building another version. Clean
    # package artifacts with identical names/versions, never user caches.
    target = work / "build"
    app = work / stage / "orchard"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_PROFILE_DEV_DEBUG="0")
    env.pop("CARGO_BUILD_BUILD_DIR", None)
    if stage != "v0.4":
        subprocess.run(["cargo", "clean", "--locked", "--profile", "dev", "-p", "nuages",
                        "-p", "nuages-derive", "-p", "requests-log", "-p", "orchard"],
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
    if not {"requests_log", "orchard", "notes_app", "nuages", "nuages_derive"}.issubset(built):
        raise SystemExit("Expected a newly compiled application, module, runtime and derive.")
    print(f"Orchard {stage}: built={len(built)}, reused={len(fresh)}", flush=True)
    binary = work / stage / "service"
    shutil.copy2(target / "debug/orchard", binary)
    return binary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, default=ROOT, help="trusted Git checkout containing P50")
    parser.add_argument("--p58", type=Path, default=ROOT, help="trusted Git checkout containing P58")
    parser.add_argument("--servers", action="store_true", help="include this checkout's private PG and MySQL fixtures")
    args = parser.parse_args()
    if not __debug__:
        parser.error("run without Python optimization")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    print(f"Orchard revisions {BASE}, {PREVIOUS} to {sha}", flush=True)
    with tempfile.TemporaryDirectory(prefix="nuages-orchard-") as temp:
        root = Path(temp).resolve()
        materialize(root, sha, args.previous, args.p58)
        binaries = {stage: build(root, stage, args.servers)
                    for stage in ("v0.4", "installed", "bridge", "v0.5", "v0.6")}
        for engine in (("sqlite", "pg", "mysql") if args.servers else ("sqlite",)):
            subprocess.run([sys.executable, "-B", root / "rehearse.py", engine,
                            "--old-bin", binaries["v0.4"], "--bridge-bin", binaries["bridge"],
                            "--new-bin", binaries["v0.5"], "--checkout", ROOT], cwd=root, check=True)
            subprocess.run([sys.executable, "-B", root / "repairs.py", engine,
                            binaries["installed"], binaries["v0.5"], binaries["v0.6"],
                            "--checkout", ROOT], cwd=root, check=True)



if __name__ == "__main__":
    os.umask(0o077)
    main()
