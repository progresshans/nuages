"""Manual release measurements from the workspace's existing verify binaries."""
from contextlib import ExitStack
from functools import cache
import hashlib
import json
import os
from pathlib import Path
import resource
import re
import runpy
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent


def require(ok):
    if not ok:
        raise ValueError("incomplete workload evidence")


def count(value):
    require(type(value) is int and value >= 0)
    return value


def table(header, rows):
    lines = [" | ".join(header), " | ".join("---" for _ in header)]
    lines.extend(" | ".join(map(str, row)) for row in rows)
    return "\n".join(lines)


def report(title, text):
    section = f"### {title}\n\n{text}\n\n"
    print(section, flush=True)
    if path := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(path, "a", encoding="utf-8") as output:
            output.write(section)


def listing(engine, lines):
    expected = {(p, m) for p in ("callback", "sql") for m in ("search", "page", "cursor", "admin")}
    results = []
    for line in lines:
        data = json.loads(line)
        key = data["policy"], data["mode"]
        require(data["engine"] == engine and key in expected)
        expected.remove(key)
        require(data["page"] == 200 and data["items"] == 20 and data["has_next"] is True)
        n, sql, rows, actor, calls, median, p95 = (count(data[field]) for field in
            ("n", "statements", "rows", "actor_fields", "callbacks", "median_ns", "p95_ns"))
        require(n == 21 and sql > 0 and rows >= 21 and actor > 0)
        if key[1] == "admin":
            # Includes authentication and the staff-grant lookup.
            require(calls == (0 if key[0] == "sql" else 4573))
        elif key[0] == "sql":
            require((sql, rows, calls) == (1, 21, 0))
        else:
            require(0 < calls <= rows)
        results.append([*key, n, sql, rows, actor, calls, f"{median/1e6:.3f}", f"{p95/1e6:.3f}"])
    require(not expected)
    return table(["Policy", "Read", "N", "SQL", "Rows", "Actor", "Callbacks", "p50 ms", "p95 ms"], results)


def directory(engine, lines):
    require(len(lines) == 1)
    data = json.loads(lines[0])
    require(data["engine"] == engine and data["talks"] == 8192 and data["samples"] == 41)
    nodes = data["plan"]["nodes"]
    require(isinstance(nodes, list) and nodes)
    cursor, request = data["cursor"], data["request"]
    require(cursor["statements"] == 1 and cursor["rows"] == data["page_size"] + 1)
    require(data["page_size"] == 20)
    metrics = [count(request[field]) for field in ("statements", "fetches", "rows", "bytes")]
    parts = [(shape, part, count(data[shape][part]["median_ns"]), count(data[shape][part]["p95_ns"]))
             for shape in ("model", "projection") for part in ("fetch", "summary", "json")]
    return (f"Cursor 1 SQL / 21 rows. Plan nodes {len(nodes)}, indexed "
            f"{sum(bool(node.get('index')) for node in nodes)}. "
            f"Request SQL/fetches/rows/bytes {'/'.join(map(str, metrics))}.\n\n" +
            table(["Shape", "Phase", "p50 ns", "p95 ns"], parts))


def percentiles(record):
    values = [count(record[key]) for key in ("p50", "p95", "p99")]
    require(values == sorted(values))
    return values


def password_activity(data, completed, rejected, cancelled=0):
    activity = data["password"]
    for field in ("workers", "running", "queued", "completed", "rejected", "timed_out",
                  "cancelled", "wait_us", "compute_us"):
        count(activity[field])
    require(activity["workers"] > 0)
    if activity["queue_capacity"] is not None:
        count(activity["queue_capacity"])
    if activity["max_wait_ms"] is not None:
        require(count(activity["max_wait_ms"]) > 0)
    require(activity["completed"] == completed and activity["cancelled"] == cancelled)
    require(activity["rejected"] + activity["timed_out"] == rejected)
    require(activity["running"] == 0)
    if completed:
        require(activity["compute_us"] > 0)
    return activity


def agenda_login_exercises(transition, overload):
    require(transition["initial"] == ["legacy", "optional", "compact"])
    require(transition["migrated"] == ["compact", "optional", "compact"])
    require(transition["recovered"] == ["compact", "legacy", "compact"])
    times = [count(duration) for duration in transition["login_us"]]
    require(len(times) == 3 and min(times) > 0)
    mixed_read = count(transition["guide_us"])
    require(password_activity(transition, 3, 0)["queued"] == 0)
    require(count(overload["concurrency"]) == 12 and count(overload["queued"]) == 1)
    require(count(overload["throttled"]) == 1 and count(overload["unavailable"]) == 11)
    require(count(overload["guides"]) == 2)
    activity = password_activity(overload, 1, 11, cancelled=1)
    require(activity["workers"] == 1 and activity["queue_capacity"] == 0 and
            activity["max_wait_ms"] == 60000 and activity["timed_out"] == 0 and
            activity["queued"] == 0)
    rejected = percentiles(overload["rejection_latency_us"])
    guide = percentiles(overload["guide_latency_us"])
    retry = count(overload["retry_us"])
    return (f"Mixed sign-ins (one per profile, µs): 19→7 MiB {times[0]}, PBKDF2 {times[1]}, "
            f"7 MiB {times[2]}, public read {mixed_read}. Checked stored profiles before and after migration, "
            "reader-compatible rollback, session continuity and password reset.\n\n"
            f"One slot held before dispatch. 1 × 429, 11 × 503 (p95 {rejected[1]} µs), "
            f"2 public reads (p95 {guide[1]} µs). After cancellation, login 200 in {retry} µs.")


def agenda(engine, lines):
    expected = {(case, width) for case in ("guide", "report", "reserve", "login") for width in (2, 12)}
    results, logins, exercises = [], [], {}
    for line in lines:
        data = json.loads(line)
        operation = data["operation"]
        require(data["engine"] == engine and count(data["pool"]) == 4)
        if operation in ("transition", "overload"):
            require(operation not in exercises)
            exercises[operation] = data
            continue
        key = operation, count(data["concurrency"])
        require(key in expected)
        expected.remove(key)
        n, conflicts, errors, rejected, queries, attempts, waited = (count(data[field]) for field in
            ("n", "conflicts", "errors", "password_rejections", "sqlx_queries", "db_acquires", "db_wait_us"))
        require(n == (24 if operation == "login" else 120) and attempts > 0 and queries > 0)
        require(count(data["db_failures"]) == count(data["db_cancelled"]) == 0)
        require(conflicts == (60 if operation == "reserve" else 0))
        require(errors == rejected < n and (not rejected or key == ("login", 12)))
        successes = n - errors - conflicts
        statuses = {code: count(number) for code, number in data["statuses"].items()}
        wanted = {"201" if operation == "reserve" else "200": successes}
        if conflicts:
            wanted["409"] = conflicts
        if rejected:
            wanted["503"] = rejected
        require(statuses == wanted)
        timing = percentiles(data["latency_us"])
        success = percentiles(data["success_latency_us"])
        refusal = data["rejection_latency_us"]
        require((refusal is None) == (rejected == 0))
        activity = password_activity(data, successes if operation == "login" else 0, rejected)
        results.append([*key, n, conflicts, rejected, *timing[:2], queries, f"{waited/attempts:.1f}"])
        if operation == "login":
            queue = activity["queue_capacity"]
            logins.append([key[1], activity["workers"], queue if queue is not None else "unset", successes, *success,
                           activity["rejected"], activity["timed_out"],
                           percentiles(refusal)[1] if rejected else "–",
                           f"{activity['wait_us']/successes:.1f}", f"{activity['compute_us']/successes:.1f}"])
    require(not expected and len(exercises) == 2)
    return "\n\n".join([
        table(["Request", "Width", "N", "409", "503", "p50 µs", "p95 µs", "SQLx", "Mean DB wait µs"], results),
        table(["Logins", "Workers", "Queue", "200", "Success p50 µs", "Success p95 µs", "Success p99 µs",
               "Full", "Expired", "503 p95 µs", "Mean wait µs", "Mean compute µs"], logins),
        agenda_login_exercises(exercises["transition"], exercises["overload"]),
    ])


def shop(engine, lines):
    expected = {(case, n) for case in ("place", "replay", "list") for n in (1, 20)}
    expected.update((case, 20) for case in ("spending_by_order", "spending_batched"))
    modes = ("bulk_ignore", "bulk_update")
    batches = {(mode, n) for mode in modes for n in (0, 1, 10, 20)}
    recovery = set(modes)
    results, writes, rejected = [], [], []
    for line in lines:
        entries = [field.split("=", 1) for field in line.split()]
        data = dict(entries)
        require(len(data) == len(entries) and data["engine"] == engine)
        op, size, n = data["operation"], int(data["size"]), int(data["n"])
        if op == "bulk_rollback":
            mode = data["mode"]
            require(mode in recovery and data["error"] == "duplicate" and size == 3 and n == 1)
            recovery.remove(mode)
            sql, restored, committed, elapsed = (count(int(data[k])) for k in
                ("statements", "restored", "committed", "latency_us"))
            require(sql > 0 and restored == 2 and committed == 3)
            rejected.append([mode, size, sql, restored, committed, elapsed])
            continue
        require(n == 9)
        if op in modes:
            conflicts = count(int(data["conflicts"]))
            require(size == 20 and (op, conflicts) in batches)
            batches.remove((op, conflicts))
            inserted, updated, ignored = (count(int(data[k])) for k in ("inserted", "updated", "ignored"))
            require(inserted == size - conflicts and updated + ignored == conflicts)
            require(updated == (conflicts if op == "bulk_update" else 0))
            low, sql, high, fetches, rows, affected, elapsed = (count(int(data[k])) for k in
                ("statements_min", "statements_median", "statements_max", "fetches_median",
                 "returned_median", "affected_median", "latency_median_us"))
            # An INSERT without RETURNING may have zero fetches. Affected
            # rows describe driver work, independently of the verified result.
            require(0 < low <= sql <= high and fetches <= sql)
            binds, largest = (count(int(data[k])) for k in ("binds_median", "largest_statement_binds"))
            require(binds > 0 and largest > 0)
            writes.append([op, f"{conflicts}/{size}", n, inserted, updated, ignored,
                           f"{low}/{sql}/{high}", fetches, rows, affected, binds, largest, elapsed])
            continue
        key = op, size
        require(key in expected)
        expected.remove(key)
        values = [count(int(data[field])) for field in ("statements_median", "fetches_median",
                  "returned_median", "affected_median", "bytes_median", "latency_median_us")]
        require(values[0] >= values[1] > 0)
        results.append([*key, *values])
    require(not expected and not batches and not recovery)
    return "\n\n".join([
        table(["Request", "Size", "SQL", "Fetches", "Rows", "Changed", "Bytes", "p50 µs"], results),
        "Product batches. Stored results were verified before each sample was rolled back.",
        table(["Mode", "Conflicts", "N", "Inserted", "Updated", "Ignored", "SQL min/p50/max",
               "Fetches", "Returned", "Affected", "Binds p50", "Max binds/SQL", "p50 µs"], writes),
        "Independent unique key rejected. The surrounding transaction committed after both failures.",
        table(["Mode", "Batch", "SQL", "Restored rows", "After commit", "µs"], rejected),
    ])


def transfers(engine, lines):
    require(engine == "sqlite" and len(lines) == 1)
    columns = ("input_bytes", "retained_buffer_bytes", "retained_spill_bytes", "threshold",
               "receive_buffer_us", "receive_spill_us", "router_upload_us", "collected_bytes",
               "largest_chunk_bytes", "collect_us", "verify_us", "stream_total_us", "restart_us")
    entries = [word.split("=", 1) for word in lines[0].split()]
    measures = {key: count(int(value)) for key, value in entries}
    require(len(entries) == len(measures) == len(columns))
    require(measures["input_bytes"] == 2 * measures["collected_bytes"] > 0)
    require(measures["retained_buffer_bytes"] >= measures["input_bytes"])
    require(measures["retained_spill_bytes"] <= measures["threshold"])
    require(0 < measures["largest_chunk_bytes"] <= measures["threshold"])
    return table(["Transfer metric", "Value"], [[k, measures[k]] for k in columns])


CASES = [
    ("storage", "listing::profile::page_200", "NUAGES_LISTING", listing, "Offers page 200"),
    ("agenda-lib", "talks::volume::directory::profile", "NUAGES_DIRECTORY", directory, "Agenda directory"),
    ("agenda", "load::concurrent_agenda", "agenda_load", agenda, "Agenda concurrency"),
    ("commerce", "workload::order_and_replay_by_basket_size", "shop", shop, "Shop medians"),
]


def measure_case(binary, case, marker, engine, url, parse, *, manual=True, parameters=None, detail=""):
    # Rust's sqlite isolation guard and Python's helper must agree on the
    # system temporary root. Do not inherit application or provider settings.
    env = {"PATH": os.environ["PATH"], "LANG": "C.UTF-8", "TMPDIR": tempfile.gettempdir(),
           "DATABASE_URL": url, "NUAGES_TEST_ENGINE": engine}
    if parameters:
        env.update(parameters)
    label = f"{case} {detail}".rstrip()
    print(f"Running {label} ({engine})", flush=True)
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    started = time.monotonic()
    mode = ["--ignored"] if manual else []
    result = subprocess.run([binary, *mode, "--exact", case, "--nocapture", "--test-threads=1",
                             "--format=pretty", "--color=never"], cwd=ROOT, env=env,
                            stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE if marker == "NUAGES_LISTING" else subprocess.DEVNULL,
                            text=True, errors="replace")
    elapsed = time.monotonic() - started
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
    # libtest can return zero for a missing name. With --nocapture the first
    # measurement can share a line with the test name. Never echo raw output.
    if result.returncode or "test result: ok. 1 passed; 0 failed; 0 ignored;" not in result.stdout:
        # Only project file names, line numbers and integer assertion operands
        # may leave the process. Never copy a server URL or raw diagnostic.
        failure = ""
        if marker == "NUAGES_LISTING":
            location = re.search(r"panicked at .*/(listing/profile\.rs:\d+:\d+)", result.stderr)
            if location:
                failure = f" at {location[1]}"
                values = re.search(r"left: (\d+)\s+right: (\d+)", result.stderr)
                if values:
                    failure += f" (left {values[1]}, right {values[2]})"
            failure += f" after {result.stdout.count('NUAGES_LISTING ')} cases"
        raise RuntimeError(f"{engine} {label}: expected one passing measurement, exit {result.returncode}{failure}")
    try:
        lines = result.stdout.replace(f"test {case} ... ", "\n", 1).splitlines()
        metrics = parse(engine, [s[len(marker)+1:] for s in lines if s.startswith(marker + " ")])
    except (KeyError, TypeError, ValueError, ArithmeticError, AttributeError):
        raise RuntimeError(f"{engine} {label}: incomplete or invalid metrics") from None
    return metrics, elapsed, cpu


def run_case(binary, case, marker, engine, url, parse, *, manual=True):
    metrics, elapsed, cpu = measure_case(binary, case, marker, engine, url, parse, manual=manual)
    return f"Test process wall {elapsed:.2f}s, CPU {cpu:.2f}s.\n\n{metrics}"


@cache
def peer_checksum(shape, accessed, label_bytes):
    digest = hashlib.sha256()
    for position in range(1, accessed + 1):
        digest.update(position.to_bytes(8, "big"))
        ordinal = position if shape == "unique" else 0
        for part in range(label_bytes // 64):
            block = hashlib.sha256(f"{ordinal}:{part}".encode("ascii")).hexdigest()
            digest.update(block.encode("ascii"))
    return digest.hexdigest()


def peer_metrics(engine, lines, mode, shape, accessed):
    require(len(lines) == (1 if mode == "seed" else 2))
    data = json.loads(lines[0])
    require(data["mode"] == mode and data["engine"] == engine)
    parents, width = count(data["parents"]), count(data["label_bytes"])
    require(parents == 512 and width == 4096)
    if mode == "seed":
        return parents
    require(data["shape"] == shape and count(data["accessed"]) == accessed)
    require(count(data["samples"]) == 3 and data["checksum"] == peer_checksum(shape, accessed, width))
    prefix, separator, value = lines[1].partition("=")
    require(prefix == "peak_rss_bytes" and separator and value.isascii() and value.isdecimal())
    peak = int(value)
    sql, fetches, rows, binds, elapsed = (count(data[key]) for key in
        ("statements", "fetches", "rows", "binds", "median_ns"))
    require(sql == fetches > 0 and rows >= parents and min(peak, elapsed, binds) > 0)
    return [shape, f"{accessed}/{parents}", mode, sql, rows, binds, f"{elapsed/1e6:.3f}",
            f"{peak/2**20:.2f}"]


def peer_cost(binary, name, engine, isolated):
    # Each reader reopens the same migration project and seeded database.
    # The private project owns SQLite. Server databases use the ordinary
    # short-lived test credential and are removed after all readers exit.
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="nuages-peer-"))).resolve()
        (root / ".nuages-peer-cost").touch(exist_ok=False)
        url = "" if engine == "sqlite" else stack.enter_context(isolated(name))[0]

        def sample(mode, shape="", accessed=0):
            parameters = {"NUAGES_PEER_ROOT": str(root), "NUAGES_PEER_MODE": mode,
                          "NUAGES_PEER_SHAPE": shape, "NUAGES_PEER_ACCESSED": str(accessed)}

            def parse(backend, lines):
                return peer_metrics(backend, lines, mode, shape, accessed)

            detail = mode if mode == "seed" else f"{mode} {shape} {accessed}/{parents}"
            return measure_case(binary, "peer_cost::measure", "NUAGES_BULK", engine, url, parse,
                                parameters=parameters, detail=detail)[0]

        parents = sample("seed")
        results = [sample(mode, shape, accessed)
                   for shape in ("shared", "unique")
                   for accessed in (1, parents)
                   for mode in ("single", "peers", "with", "prefetch")]
    return ("512 products per slice, one shared brand or one per product. Each requested 4 KiB label "
            "and its parent position were checked against an independent SHA-256 digest. "
            "Median of 3 reads after warmup, including consumption in a pinned snapshot. "
            "Peak RSS covers one fresh reader process per row, excluding setup in the seed process.\n\n" +
            table(["Targets", "Accessed", "Mode", "SQL", "Rows", "Binds", "p50 ms", "Peak MiB"], results))


def bulk(binaries):
    # The bulk fixtures deliberately require a private SQLite file and a
    # fresh reader process per mode. Keep their existing checksum/RSS checks.
    tools = runpy.run_path(str(ROOT / "dev/bulk"))
    apps = {app: binaries[f"{app}-lib"] for app in ("agenda", "supply")}
    sizes = [10000, 100000]
    expected = {(app, n, mode) for app in apps for n in sizes
                for mode in ("all", "project-all", "stream", "project", "cursor")}
    expected.update(("supply", n, "window") for n in sizes)
    rows = []
    try:
        for app, n, mode, trial, checksum, rss, ms, snapshot_ms in tools["samples"](apps, sizes, 1):
            require(trial == 1 and (app, n, mode) in expected)
            expected.remove((app, n, mode))
            rows.append((app, n, mode, int(checksum), f"{rss / 2**20:.2f}", ms, snapshot_ms))
    except (SystemExit, ValueError):
        raise RuntimeError("SQLite bulk reader failed or returned incomplete metrics") from None
    if expected:
        raise RuntimeError("incomplete SQLite bulk measurements")
    return table(["App", "Rows", "Mode", "ID sum", "Peak MiB", "Process ms", "Snapshot ms"], rows)


def verify(binaries, engines, isolated):
    if (sys.platform != "linux" or os.getenv("GITHUB_ACTIONS") != "true" or
            os.getenv("GITHUB_EVENT_NAME") != "workflow_dispatch" or os.getenv("SCOPE") != "release"):
        raise RuntimeError("workloads require a dispatched Linux release candidate")
    if engines != {"pg17": "pg", "mysql84": "mysql"}:
        raise RuntimeError("expected the two release database servers")
    # Keep concurrent load inside the application. Cross-engine measurements
    # do not contend for the same runner's CPUs or password queue.
    for name, engine in {"sqlite": "sqlite", **engines}.items():
        for target, case, marker, parse, title in CASES:
            with isolated(name) as (url, _, _):
                metrics = run_case(binaries[target], case, marker, engine, url, parse)
            report(f"{name} · {title} · verify", metrics)
        report(f"{name} · related fields · verify", peer_cost(binaries["storage"], name, engine, isolated))
        if name == "sqlite":
            report("sqlite · bulk readers · verify", bulk(binaries))
            # Unit output is captured in the ordinary workspace run. Rerun
            # this one fixture from the same binary for numeric observations.
            case = "client::attachments::large_documents_bound_buffering_release_disconnected_streams_and_survive_restart"
            metrics = run_case(binaries["nuages"], case, "NUAGES_FILES_TRANSFER",
                               "sqlite", "", transfers, manual=False)
            report("sqlite · upload buffers and response chunks · verify", metrics)
