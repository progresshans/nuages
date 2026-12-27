#!/usr/bin/env python3
"""Run the P50 application, an unchanged upgrade and the expanded consumer."""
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


def extract(repo, revision, dest):
    # Export committed files only. This also excludes local service state.
    data = subprocess.check_output(["git", "archive", "--format=tar", revision], cwd=repo)
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        archive.extractall(dest, filter="data")


def materialize(work, source, previous):
    """Each version uses a separate project root, target and Cargo.lock."""
    extract(previous, BASE, work / "v0.4/nuages")
    extract(ROOT, source, work / "v0.5/nuages")
    case = work / "v0.5/nuages/dev/orchard"
    for path in case.glob("*.py"):
        shutil.copyfile(path, work / path.name)
    for stage in ("v0.4", "bridge", "v0.5"):
        shutil.copytree(case / "v0.4", work / stage, dirs_exist_ok=True)
    # Both updated executables link the same, immutable new framework.
    (work / "bridge/nuages").symlink_to(work / "v0.5/nuages", target_is_directory=True)
    shutil.copytree(case / "v0.5", work / "v0.5", dirs_exist_ok=True)
    for file in ("Cargo.toml", "Cargo.lock"):
        path = work / "v0.5/orchard" / file
        text = path.read_text()
        old = 'name = "orchard"\nversion = "0.4.0"' if file == "Cargo.lock" else 'version = "0.4.0"'
        if text.count(old) != 1:
            raise SystemExit("Review the previous Orchard package identifier before continuing.")
        path.write_text(text.replace(old, old.replace("0.4.0", "0.5.0")))


def build(work, stage, servers):
    target = work / stage / "target"
    app = work / stage / "orchard"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target), CARGO_INCREMENTAL="0",
               CARGO_PROFILE_DEV_DEBUG="0")
    if stage != "v0.4":
        # Start from independent copies of the warmed dependencies. Never
        # share a writable output or reuse an app, runtime or macro binary.
        seed = work / "v0.4/target"
        if sys.platform == "darwin":
            subprocess.run(["cp", "-cR", seed, target], check=True)
        else:
            subprocess.run(["cp", "-a", "--reflink=auto", seed, target], check=True)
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
    return target / "debug/orchard"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--previous", type=Path, default=ROOT, help="trusted Git checkout containing P50")
    parser.add_argument("--servers", action="store_true", help="include this checkout's private PG and MySQL fixtures")
    args = parser.parse_args()
    if not __debug__:
        parser.error("run without Python optimization")
    sha = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    print(f"Orchard revisions {BASE} to {sha}", flush=True)
    with tempfile.TemporaryDirectory(prefix="nuages-orchard-") as temp:
        root = Path(temp).resolve()
        materialize(root, sha, args.previous)
        binaries = []
        for stage, flag in [("v0.4", "--old-bin"), ("bridge", "--bridge-bin"), ("v0.5", "--new-bin")]:
            binaries.extend([flag, build(root, stage, args.servers)])
        for engine in (("sqlite", "pg", "mysql") if args.servers else ("sqlite",)):
            subprocess.run([sys.executable, "-B", root / "rehearse.py", engine, *binaries,
                            "--checkout", ROOT], cwd=root, check=True)


if __name__ == "__main__":
    os.umask(0o077)
    main()
