"""Compare two Nuages revisions using disposable databases from the repository helper."""
import argparse
import csv
import json
import os
from pathlib import Path
import shutil
import statistics
import subprocess as sp
import tempfile

BASE = "d57c99b27b3cd22792dbd3e92c2dcc9018e27186"
HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PAGES = (1, 25, 100, 200, 210, 211, 240, 241)
MODES = ("static", "observer", "masked")
KINDS = ("plain", "search", "flag")
RUNS = 6


def environment():
    # The db helper supplies an isolated database shared by the three policies in one run.
    return {k: v for k, v in os.environ.items()
            if not k.startswith(("NUAGES_", "AGENDA_", "SQLX_")) and k != "DATABASE_URL"}


def build(where, side, revision, engines):
    source = where / side
    source.mkdir()
    archive = where / "src.tar"
    sp.run(["git", "-c", "core.autocrlf=false", "-c", "core.eol=lf",
            "archive", "--output", archive, revision], cwd=ROOT, check=True)
    sp.run(["tar", "-xf", archive], cwd=source, check=True)
    example = source / "crates/nuages/examples/list_cost.rs"
    example.parent.mkdir(exist_ok=True)
    shutil.copyfile(HERE / "probe.rs", example)
    # Archive timestamps reflect commit dates. Rebuild both path crates,
    # sharing the compiled third-party dependencies between the two versions.
    for package in ("nuages", "nuages-derive"):
        (source / f"crates/{package}/src/lib.rs").touch(exist_ok=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", where / "target")).resolve()
    drivers = ["postgres" if e == "pg" else e for e in engines]
    cmd = ["cargo", "rustc", "--release", "--locked", "-p", "nuages",
           "--features", ",".join(drivers), "--example", "list_cost",
           "--", "--check-cfg=cfg(before)"]
    if side == "before":
        cmd.extend(["--cfg", "before"])
    sp.run(cmd, cwd=source, env=dict(environment(), CARGO_TARGET_DIR=str(target)), check=True)
    return shutil.copy(target / "release/examples/list_cost", where / f"{side}-list")


def expected(mode, kind, page):
    # Independent oracle for the default descending key order. Every eighth
    # key loses two fields in the masked variant, including the search input.
    ids = [i for i in range(4800, 0, -1)
           if mode != "masked" or kind == "plain" or i % 8]
    items = []
    for i in ids[(page - 1) * 20:page * 20]:
        item = dict(id=str(i), amount="3", version=1, note=None)
        if mode != "masked" or i % 8:
            item.update(title="prod", enabled=True)
        items.append(item)
    return dict(page=page, has_next=len(ids) > page * 20, items=items)


def check_run(output):
    responses, samples = {}, []
    for line in output.splitlines():
        if line.startswith("response "):
            _, mode, kind, page, raw = line.split(" ", 4)
            key = (mode, kind, int(page))
            if key in responses or json.loads(raw) != expected(*key):
                raise ValueError(f"page mismatch {key}")
            responses[key] = True
        elif line.startswith("sample "):
            samples.append(json.loads(line[7:]))
    keys = {(m, k, p) for m in MODES for k in KINDS for p in PAGES}
    measured = {(*key, i) for key in keys if key[2] <= 200 for i in range(1, 8)}
    actual = {(r["mode"], r["kind"], r["page"], r["sample"]) for r in samples}
    if responses.keys() != keys or len(samples) != len(measured) or measured != actual:
        raise ValueError("incomplete run")
    return samples


def write_csv(path, rows):
    with path.open("x", encoding="utf-8", newline="") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)


def measure(binaries, out, engine):
    samples = []
    for run in range(1, RUNS + 1):
        order = ("before", "after") if run % 2 else ("after", "before")
        for side in order:
            output = sp.check_output([ROOT / "db", "test", engine, "--", binaries[side]],
                                     cwd=ROOT, text=True,
                                     env=dict(environment(), NUAGES_TEST_ENGINE=engine))
            rows = check_run(output)
            samples.extend(dict(engine=engine, side=side, run=run, **row) for row in rows)
            print(f"{engine} {side} round {run} verified {len(rows)} timed requests", flush=True)
    out.mkdir(parents=True, exist_ok=False)
    write_csv(out / "samples.csv", samples)
    summary = summarize(samples, engine)
    write_csv(out / "summary.csv", summary)
    for record in summary:
        if record["page"] == 200:
            print(record)


def summarize(samples, engine):
    summary = []
    for mode in MODES:
        for kind in KINDS:
            for page in PAGES[:4]:
                for side in ("before", "after"):
                    rows = [r for r in samples if (r["side"], r["mode"], r["kind"], r["page"])
                            == (side, mode, kind, page)]
                    record = dict(engine=engine, mode=mode, kind=kind, page=page,
                                  side=side, samples=len(rows))
                    expected_runs = {(i, j) for i in range(1, RUNS + 1) for j in range(1, 8)}
                    if len(rows) != len(expected_runs) or expected_runs != {
                        (r["run"], r["sample"]) for r in rows
                    }:
                        raise ValueError(f"incomplete samples for {record}")
                    for key in ("actor_fields", "row_rules", "sql", "rows_returned"):
                        values = {r[key] for r in rows}
                        if len(values) != 1:
                            raise ValueError(f"varying {key} for {record}")
                        record[key] = values.pop()
                    if record["sql"] < 1 or record["rows_returned"] < 20:
                        raise ValueError(f"missing SQLx observation for {record}")
                    record["total_sql_median"] = statistics.median(r["total_sql"] for r in rows)
                    times = sorted(r["ns"] for r in rows)
                    record.update(median_ns=statistics.median(times),
                                  p95_ns=times[(95 * len(times) + 99) // 100 - 1])
                    summary.append(record)
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--after", default="HEAD", help="P17 commit to build")
    parser.add_argument("--out", type=Path, required=True, help="new directory for per-engine CSVs")
    parser.add_argument("--engines", nargs="+", default=["sqlite"], choices=("sqlite", "pg", "mysql"))
    args = parser.parse_args()
    revision = sp.check_output(["git", "rev-parse", "--verify", "--end-of-options",
                                args.after + "^{commit}"], cwd=ROOT, text=True).strip()
    print(f"before {BASE}\nafter  {revision}", flush=True)
    with tempfile.TemporaryDirectory(prefix="nuages-listing-") as temp:
        root = Path(temp).resolve()
        out = args.out.resolve()
        if out.exists():
            parser.error("--out must be a new directory")
        engines = list(dict.fromkeys(args.engines))
        binaries = {side: build(root, side, sha, engines)
                    for side, sha in (("before", BASE), ("after", revision))}
        for engine in engines:
            measure(binaries, out / engine, engine)


if __name__ == "__main__":
    main()
