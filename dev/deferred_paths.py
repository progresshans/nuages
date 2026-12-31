"""Isolated two-hop syntax comparison. One optimized harness, no timed DDL."""
from contextlib import ExitStack
from pathlib import Path
import argparse
import json
import runpy
import subprocess
import tempfile
import time

from workloads import count, measure_case, peer_checksum, report, require, table


ROOT = Path(__file__).resolve().parent.parent
db = runpy.run_path(str(ROOT / "db"))
MODES = ("load", "field", "method", "with", "values")


def build(smoke):
    profile = "verify" if smoke else "bench"
    drivers = "sqlite" if smoke else "sqlite,postgres,mysql"
    start = time.monotonic()
    result = db["cargo"]("test", "--no-run", "--locked", "--profile", profile, "-p", "nuages",
                         "--no-default-features", "--features", drivers,
                         "--bench", "deferred_paths", "--message-format=json-render-diagnostics",
                         stdout=subprocess.PIPE, check=True)
    outputs = [json.loads(line) for line in result.stdout.splitlines()]
    executables = [Path(x["executable"]) for x in outputs
                   if x.get("executable") and x["target"]["name"] == "deferred_paths"]
    require(len(executables) == 1)
    binary = executables[0]
    print(f"{profile} · {drivers} · {time.monotonic()-start:.2f}s · {binary.stat().st_size} bytes",
          flush=True)
    return binary


def compare(binary, name, engine, smoke):
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="nuages-access-"))).resolve()
        (root / ".nuages-peer-cost").touch(exist_ok=False)
        url = "" if engine == "sqlite" else stack.enter_context(db["isolated"](name))[0]

        def run(mode, shape="", accessed=0):
            def parse(actual, lines):
                require(len(lines) == (1 if mode == "seed" else 2))
                data = json.loads(lines[0])
                require(data["mode"] == mode and data["engine"] == actual)
                parents, width = count(data["parents"]), count(data["label_bytes"])
                require(parents == 512 and width == 4096)
                if mode == "seed":
                    return parents
                require(data["shape"] == shape and count(data["accessed"]) == accessed)
                require(data["checksum"] == peer_checksum(shape, accessed, width))
                sql, fetches, rows, binds, ns, extra, base = (count(data[k]) for k in
                    ("statements", "fetches", "rows", "binds", "median_ns", "extra", "row_size"))
                lazy = mode in ("load", "method", "field")
                require(sql == fetches == (1 + accessed if lazy else 1))
                require(rows == parents + (accessed if lazy else 0))
                require((extra > 0) == (mode == "field") and count(data["samples"]) == 7)
                peak = int(lines[1].removeprefix("peak_rss_bytes="))
                require(lines[1].startswith("peak_rss_bytes=") and min(ns, peak, base) > 0)
                return [shape, accessed, mode, sql, rows, binds, base, extra, f"{ns/1e6:.4f}", f"{peak/2**20:.2f}"]

            params = {"NUAGES_PEER_ROOT": str(root), "NUAGES_PEER_MODE": mode,
                      "NUAGES_PEER_SHAPE": shape, "NUAGES_PEER_ACCESSED": str(accessed)}
            return measure_case(binary, "measure", "NUAGES_BULK", engine, url, parse,
                                parameters=params, detail=f"{mode} {shape} {accessed}")[0]

        size = run("seed")
        results = []
        for i, shape in enumerate(("shared",) if smoke else ("shared", "unique")):
            for j, accessed in enumerate((1,) if smoke else (1, size)):
                # Vary execution order across shapes. Each process warms its
                # own connection before measuring in the same snapshot.
                order = MODES if (i + j) % 2 == 0 else MODES[::-1]
                readings = [run(mode, shape, accessed) for mode in order]
                require(len({tuple(r[3:7]) for r in readings if r[2] in MODES[:3]}) == 1)
                results.extend(readings)
        report(f"{name} · two-hop access · {'smoke' if smoke else 'optimized'}",
               table(["Targets", "Accessed", "Mode", "SQL", "Rows", "Binds", "Model B",
                      "Proxy B", "p50 ms", "Peak MiB"], results))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--smoke", action="store_true", help="Verify one SQLite scenario")
    args = parser.parse_args()
    binary = build(args.smoke)
    compare(binary, "sqlite", "sqlite", args.smoke)
    if not args.smoke:
        for name, engine in (("pg17", "pg"), ("mysql84", "mysql")):
            compare(binary, name, engine, False)
