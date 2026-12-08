"""The CRUD comparisons of the v1.0 performance apparatus (benchmarks/PREREGISTRATION-v1.0.md, a draft until the
integrator commits it as final):

- PROG-NFR-08: the Fortis service on the VM against the plain PHP and plain Ruby development baselines, each
  reported separately, never as "the slower of the two";
- PROG-NFR-10: the Fortis service built natively against the Rust reference, which is compiled as `fortisc build`
  compiles a program and linked against the very builds of Tokio, hyper, rusqlite over bundled SQLite and ring that
  the native service links, with the same telemetry; both its latency and its throughput must keep the budget;
- PROG-NFR-06's B half: the VM service's start, from the process's start to its first answered request.

  python3 -I benchmarks/crud/crud_bench.py build --json PATH      every binary the comparisons run, before measuring
  python3 -I benchmarks/crud/crud_bench.py nfr08 [--smoke] [--tools PATH] [--calibration PATH] [--json PATH] [--php PATH] [--ruby PATH]
  python3 -I benchmarks/crud/crud_bench.py nfr10 [--smoke] [--tools PATH] [--calibration PATH] [--json PATH]
  python3 -I benchmarks/crud/crud_bench.py calibrate nfr08|nfr10 [--smoke] [--tools PATH] [--json PATH]
  python3 -I benchmarks/crud/crud_bench.py start [--smoke] [--json PATH]
  python3 -I benchmarks/crud/crud_bench.py contract IMPLEMENTATION... [--tools PATH] [--php PATH] [--ruby PATH]

The implementations are `fortis-vm`, `fortis-native`, `php`, `ruby` and `rust`, all serving benchmarks/crud's one
service on 127.0.0.1. Every invocation works in a directory of its own under build/bench/crud/runs, which it never
removes, so every attempt's files stay where they were written.

`build` builds every binary, under one declared build environment (`build_env`: nothing inherited, so no RUSTFLAGS,
CARGO_ENCODED_RUSTFLAGS, CFLAGS, LIBSQLITE3_FLAGS or SQLITE_MAX_* reaches one build and not another): fortisc and its
workspace (the VM and the SQLite it links), the CRUD apparatus's Rust half (its unit tests, then the load generator),
the native service (`fortisc build`, which builds the native runtime's dependency directory), the Rust reference
(rustc with `fortisc build`'s own flags, against that directory's builds of the crates it shares with the native
service), and the same reference source against fortisc's own dependency builds, which only probes the VM's SQLite.
It records every binary's sha256, the flags and the linked builds. `v1_quiet.py` runs it before its first step and
passes `--tools` to the steps, so that nothing is built after the machine has settled; without `--tools` an
invocation builds for itself first.

Then, before anything is measured:

1. PHP and Ruby are found at their pinned versions (`PINS`, and the gems server.rb names), never installed. A
   baseline whose interpreter, extension, gem or version is missing or different is reported as not run, with what
   is missing, and the rest of the comparison still runs;
2. a template database is written: the Fortis model's table and ITEMS seeded rows, in WAL mode;
3. every implementation's effective SQLite settings are probed through its own binding (PHP through the same
   development server and flags it is measured with; the Fortis services through the reference compiled against
   their own SQLite builds) and must be the data kit's, durability included (`synchronous` FULL and WAL);
4. every implementation must pass the contract (`contract_exchanges`): for each request, the status, content type,
   headers and body the contract itself fixes, byte for byte once the request's random ID is put in; one access
   record per response, correlated by that ID and in order, with a refused authentication's warning before it, a
   stored row outside the model reported as a runtime failure, and no other record; and the metrics each writes when
   it stops (`FORTIS_METRICS_FILE`), which must count the contract's requests and be the Fortis service's series
   line for line, less what each does when it starts. An implementation that differs is not measured, and the
   differences are reported.

Then, for NFR-08, PHP's shared registry's cost is measured (`registry_cost`: a request's two updates of a registry
that holds every series a finished unit has, on the server's CPUs, with PHP_FLAGS), outside any timed phase: a
diagnostic, published.

Then ROUNDS rounds. A round runs every (implementation, phase) once, and the floor (`crud-floor`, a responder that
does no work) once for each latency phase, in an order drawn from a generator seeded with SEED: each on a fresh copy
of the template and a fresh server (with its CPU set: half the physical cores and their SMT siblings), after the
machine's dirty pages have been written back and a second in which the work disk must stay idle, with the load
generator on the other half. A phase sends a fixed count of untimed warm-up requests per client, then a fixed count
of measured ones, and then the apparatus checks the unit against the plan it replays itself (`planned`), never against
what the generator says it did: the generator's report must be crud-load's, whole, with the planned counts and
samples, finite figures and its CPU read whole (`generator_problems`); every line the server wrote must be a record
of a known kind or its known start and report lines (`parse_output`); one access record of the host's shape per
request, with the planned methods, routes and statuses, and no other record; the metrics' requests, durations,
database operations and in-flight gauge; the rows; that the server was still running when it was stopped; that the
machine's counters were read and rose (a missing, malformed or backwards reading is unknown, never zero); and that the
generator's busiest thread and the generator as a whole, over its measured window, stayed under GENERATOR_SHARE. Each
unit's storage is read over a window that opens before its server starts and closes once its writes are on the disk
(the `sync` after it), and is attributed (X-1272): the apparatus counts its own traffic (the runner's /proc/self/io,
which holds every process it started and reaped in the window, each read before it was reaped), and the work disk's
traffic beyond that and the writeback tolerance (`attribution`) is someone else's, which fails the unit. Each unit's
disk traffic is also held to the envelope a fit calibration froze before the run (`--calibration`, never
re-estimated from the run) and to its operational allowance (`disk_bound`, from no run). A comparison needs every
planned round of both sides, and of the floor, complete; otherwise it is not
run. A figure is judged end to end (X-1270): the median over rounds of each side as it was measured, their ratio, and
a 95% bootstrap interval of that ratio that resamples whole rounds (2,000 resamples, seed 0, nearest ranks). A
latency figure also has the adjusted reading beside it, each round's figure less that round's floor and, for PHP,
less its registry's cost; neither subtraction is validated, so that reading only withholds a verdict. A latency figure
is "met" when both readings' ratios and intervals keep the budget, "not met" when both miss it, and "inconclusive"
otherwise; a throughput figure is "met" when the ratio and the interval's far end keep the budget, "inconclusive" when
only the ratio does, and "not met" otherwise. A criterion's verdict combines its figures: met only when every one is
met. `--smoke` runs one short round to prove the apparatus works, and judges nothing; `calibrate` runs
CALIBRATION_ROUNDS full-size rounds, with NFR-10's throughput phase once more on half the generator's CPUs in each,
says whether the apparatus is fit to measure (`calibration_reasons`), and freezes the disk envelope from its units only
when each was attributed, and lay within its operational allowance and the tolerance of the smallest of its siblings
(`frozen_envelope`). Every wait has a deadline, and only processes started here are stopped.
"""
from __future__ import annotations

import collections
import datetime
import glob
import hashlib
import http.client
import json
import math
import os
import random
import re
try:
    import resource         # getrusage: POSIX only; the apparatus measures on Linux (`own_cpu`)
except ImportError:        # Windows: the module still loads, so its rules are unit-tested on every host (D-2211)
    resource = None
import select
import shutil
import signal
import socket
import sqlite3
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
SERVICE = os.path.join(HERE, "fortis")
WORK = os.path.join(ROOT, "build", "bench", "crud")
TARGET = os.path.join(ROOT, "build", "bench", "crud-target")
RUBY_GEMS = os.path.join(ROOT, "build", "bench", "ruby-gems")
KEY = "crud-bench-key"
ITEMS = 1000
SEED = 20261129
MIX = "read=50,count=10,create=15,update=15,delete=10"
CREATE_TABLE = ('CREATE TABLE IF NOT EXISTS "items" ("id" INTEGER NOT NULL PRIMARY KEY, "name" TEXT NOT NULL, '
                '"stock" INTEGER NOT NULL) STRICT')
START_DEADLINE = 180          # seconds for a server to answer its first request (the VM compiles the service first)
PHASE_DEADLINE = 1800         # seconds for one load phase
SETTLE_DEADLINE = 60          # seconds to wait for the dirty pages to be written back before a unit
SETTLED_KB = 32 * 1024        # dirty and writeback pages below which the machine counts as settled
QUIET_CPUS = 1.0              # other processes' CPU use, averaged over a unit, above which the run is not quiet
QUIET_SET_CPUS = 0.5          # the same on the server's CPU set, and on the load generator's, each
QUIET_IO_BPS = 1 << 20        # the work disk's traffic that is not the apparatus's, bytes a second: in the idle
                              # second before each unit, and in a unit beyond what attribution allows, beyond its
                              # calibrated envelope and beyond its operational allowance
IDLE_S = 1.0                  # the idle window before each unit (and after a run's last), in which the apparatus
                              # does nothing, so that every byte the work disk moves is someone else's
DEVICE_TOLERANCE = 0.25       # a unit's disk traffic may exceed the envelope a calibration froze for its
                              # implementation and phase by this fraction before the rest counts as someone else's; and
                              # a calibration unit's may exceed the smallest of its siblings' by as much
CALIBRATION_ROUNDS = 3        # a calibration's full-size rounds, whose units make the disk envelope (each unit is
SMOKE_CALIBRATION_ROUNDS = 2  # judged against the others'), and a smoke calibration's, which proves the code only
# The operational allowance of a unit's own work-disk traffic, bytes read and written (X-1271, the "analytical bound";
# the preregistration's Conditions write it out). It comes from no run: from SQLite's page size and what one row's
# write transaction and its checkpoint write in WAL mode with `synchronous` FULL, and from what btrfs reads and writes
# for each sync SQLite asks for. It is conservative, not a proven worst case: the tested conditions establish the node
# size, the allocation profiles, the metadata's size and the commit interval, not the most leaves a commit touches
# (Codex's sixth review). A unit above it is someone else's traffic or an allowance too small; one within it is not
# thereby shown to have had the disk to itself, which attribution shows (X-1272).
PAGE = 4096                   # SQLite's page size, probed for every implementation (SETTINGS)
TXN_PAGES = 8                 # pages one row's insert, update or delete writes at most: its leaf, or a balance's three
                              # siblings and two new leaves, their parent (the table's root: two levels hold the under
                              # 10,000 rows of at most 25 bytes a unit reaches), page 1 and a freelist page
WAL_FILE_PAGES = TXN_PAGES + 2  # the WAL file's pages those frames (a 24-byte header and a page each, after the WAL's
                              # 32-byte header) can touch: they straddle page boundaries
SYNCS = 3                     # the syncs SQLite makes for one write: the WAL at its commit, then the WAL and the database
                              # at the one checkpoint with work it can need (the last connection's close, or
                              # wal_autocheckpoint's 1,000 frames), which copies each of its pages back once
NODE = 16384                  # btrfs's tree block size (tested: v1_quiet.py's MACHINE)
COMMIT_BLOCKS = 40            # tree blocks one btrfs commit of this workload rewrites at most: the path to the root (at
                              # most four levels) of each leaf it changes, at most ten (two each in the subvolume, extent,
                              # checksum, free-space and root trees: the keys of the unit's own new files lie together)
METADATA_COPIES = 2           # metadata DUP (tested): each tree block written twice, and read at most once besides
SUPER_COPIES = 3              # the super block's copies a commit writes, 4 KiB each
COMMIT_INTERVAL_S = 30        # btrfs's own commit interval (the mount sets no `commit=`: tested)
SUPER_BYTES = 4096            # one copy of btrfs's super block
COMMIT_BYTES = COMMIT_BLOCKS * NODE * (METADATA_COPIES + 1) + SUPER_COPIES * SUPER_BYTES
COMMIT_WRITTEN = COMMIT_BLOCKS * NODE * METADATA_COPIES + SUPER_COPIES * SUPER_BYTES   # what of it a commit writes
COMMIT_READ = COMMIT_BLOCKS * NODE                                                     # and what it reads
WRITE_BOUND = SYNCS * COMMIT_BYTES + (WAL_FILE_PAGES + TXN_PAGES) * PAGE
GENERATOR_SHARE = 0.5         # the generator's busiest thread's share of the measured window, and the generator's
                              # share of its CPU set over that window, above which a unit fails (it may be the limit)
CALIBRATION_DRIFT = 0.10      # a calibrated unit's last tenth's median within this of its first tenth's
SENSITIVITY = 0.95            # a calibrated throughput on half the generator's CPUs at least this of the whole set's
CLK_TCK = os.sysconf("SC_CLK_TCK")
SERVER_EXITS = (0, -signal.SIGTERM, 128 + signal.SIGTERM)

# The versions the preregistration pins (Ruby's gems are server.rb's `GEMS`), and PHP's whole configuration: no
# php.ini, every setting on the command line. OPcache is on and its JIT off; sysvsem and sysvshm (PHP's own
# extensions, shipped with it) hold the registry the server's requests share.
PINS = {"php": "8.5.12", "ruby": "ruby 3.4.10 "}
PHP_FLAGS = ["-n", "-q", "-d", "extension=pdo_sqlite", "-d", "extension=sysvsem", "-d", "extension=sysvshm",
             "-d", "opcache.enable_cli=1", "-d", "opcache.jit=disable", "-d", "output_buffering=4096",
             "-d", "implicit_flush=0", "-d", "display_errors=0", "-d", "expose_php=0", "-d", "zend.assertions=-1",
             "-d", "memory_limit=128M"]
PHP_MODULES = ("PDO", "pdo_sqlite", "mbstring", "json", "Zend OPcache", "sysvsem", "sysvshm")
# What every connection's effective settings must be: the data kit's, with the durability of Fortis's SQLite, and the
# page size (SQLite's default) that the disk's operational allowance counts in.
SETTINGS = {"synchronous": 2, "journal_mode": "wal", "busy_timeout": 5000, "foreign_keys": 1, "trusted_schema": 0,
            "cell_size_check": 1, "page_size": PAGE}
# The crates the Rust reference shares with Fortis's runtime, at the same versions in both lock files; the measured
# reference links the native runtime's own builds of them (`native_dependencies`).
SHARED_CRATES = ("tokio", "hyper", "rusqlite", "libsqlite3-sys", "ring")
LINKED_CRATES = ("tokio", "hyper", "rusqlite", "libsqlite3_sys", "ring")
REFERENCE_CRATES = ("tokio", "hyper", "rusqlite", "ring")      # the crates its source names
# where fortisc gathers the prebuilt runtime's libraries, from cargo's messages (D-2182)
NATIVE_DEPS = os.path.join(ROOT, "build", "native-runtime-http-data", "release", "fortis-deps")
# `fortisc build`'s code generation for a program (compiler/crates/fortisc/src/build.rs's `rustc_args`, in the
# apparatus's digest; a unit test holds the two equal): the reference is compiled with exactly these.
PROGRAM_FLAGS = ["-C", "opt-level=3", "-C", "codegen-units=1", "-C", "panic=abort", "-C", "overflow-checks=on",
                 "-C", "strip=debuginfo"]
BUILD_PATH = "/usr/local/bin:/usr/bin:/bin"

# The kinds of request, as crud-load names them, and what each successful one is: its method, route and status, and
# the database operations the Fortis service makes for it, in order.
KINDS = ("read", "count", "create", "update", "delete")
ANSWERS = {"read": ("GET", "/items/{id}", 200), "count": ("GET", "/items", 200), "create": ("POST", "/items", 201),
           "update": ("PUT", "/items/{id}", 200), "delete": ("DELETE", "/items/{id}", 200)}
OPERATIONS = {"read": (("CONNECT", ""), ("SELECT", "items")), "count": (("CONNECT", ""), ("SELECT", "")),
              "create": (("CONNECT", ""), ("INSERT", "items")),
              "update": (("CONNECT", ""), ("SELECT", "items"), ("UPDATE", "items")),
              "delete": (("CONNECT", ""), ("SELECT", "items"), ("DELETE", "items"))}
# The database operations an implementation makes when it starts, before its first request: the Fortis services,
# Ruby and the reference open the store as the Fortis service does (two connections, then the table's CREATE);
# PHP's development server has no start, and every server here starts on an existing file.
STARTUP = {"php": {}}
SERVICE_STARTUP = {("CONNECT", ""): 2, ("CREATE", "items"): 1}


def startup_of(name):
    return STARTUP.get(name, SERVICE_STARTUP)


# The criteria: which implementations, the phases each round runs, and how each figure is judged. A phase is
# (name, connection, concurrency, warm-up requests per client, measured requests per client). `smoke` replaces the
# phases and the rounds. A figure is (phase, figure, direction, budget): the median latency of all requests (`p50`),
# of reads (`read_p50`) and of creates (`create_p50`, a write that commits), or the throughput (`rps`).
CRITERIA = {
    "nfr08": {
        "rule": "PROG-NFR-08", "subject": "fortis-vm", "baselines": ["php", "ruby"],
        "phases": [("latency", "close", 1, 200, 2000)], "rounds": 15,
        "smoke": {"phases": [("latency", "close", 1, 10, 50)], "rounds": 1},
        "judged": [("latency", "p50", "at most", 1.5), ("latency", "read_p50", "at most", 1.5),
                   ("latency", "create_p50", "at most", 1.5)],
    },
    "nfr10": {
        "rule": "PROG-NFR-10", "subject": "fortis-native", "baselines": ["rust"],
        "phases": [("latency", "keep-alive", 1, 500, 5000), ("throughput", "keep-alive", 32, 50, 1000)],
        "rounds": 15,
        "smoke": {"phases": [("latency", "keep-alive", 1, 10, 100), ("throughput", "keep-alive", 8, 5, 40)],
                  "rounds": 1},
        "judged": [("latency", "p50", "at most", 1.10), ("latency", "read_p50", "at most", 1.10),
                   ("latency", "create_p50", "at most", 1.10), ("throughput", "rps", "at least", 0.90)],
        # the calibration runs this phase once more with the load generator on half its CPUs (SENSITIVITY)
        "sensitivity": "throughput",
    },
}
START_RUNS, START_BUDGET_S = 21, 2.0
REQUEST_ID = re.compile(r"^[0-9a-f]{32}$")
DURATION = re.compile(r"^(0|[1-9][0-9]*)(\.[0-9]*[1-9])?$")


# ---- the contract --------------------------------------------------------------------------------------------------

# Rows only the contract's copy of the template holds: stored rows outside the model's refinements, which every
# implementation must refuse to return (500 `data.bad_row`, and a runtime-failure record with the decoder's detail).
BAD_ROWS = [(1001, "", 5, "string of 0 scalars outside 1..40"), (1002, "ok", 1000001, "integer outside 0..1000000"),
            (1003, "x" * 41, 1, "string of 41 scalars outside 1..40")]
TITLES = {401: "Unauthorized", 404: "Not Found", 405: "Method Not Allowed", 422: "Unprocessable Content",
          500: "Internal Server Error"}
WRONG = {"X-Api-Key": "not-the-key"}
NONE = {"X-Api-Key": None}


def encode(text):
    """A JSON string as every implementation writes it: `"` and `\\` escaped, the short escapes for backspace, form
    feed, line feed, carriage return and tab, `\\u00XX` for every other control character, everything else as it is."""
    short = {'"': '\\"', "\\": "\\\\", "\b": "\\b", "\f": "\\f", "\n": "\\n", "\r": "\\r", "\t": "\\t"}
    return '"' + "".join(short.get(c) or (f"\\u{ord(c):04x}" if ord(c) < 0x20 else c) for c in text) + '"'


def item(i, name, stock):
    return '{"id":%d,"name":%s,"stock":%d}' % (i, encode(name), stock)


def problem(status, code, parameter=None):
    """A problem body with `{rid}` where the request's ID goes, in the Fortis host's field order."""
    body = '{"type":"about:blank","title":"%s","status":%d,"code":"%s","requestId":"{rid}"' % (TITLES[status], status, code)
    return body + (',"parameter":"%s"}' % parameter if parameter else "}")


def contract_exchanges():
    """The contract: dicts of the request (`method`, `path`, `body`, `headers`) and everything its answer must be
    (`status`, `answer` with `{rid}` for the request's ID, `route` and `failure` for its access record, `reason` for
    a refused authentication's warning, `allow` for a 405, `bad_row` for the runtime failure a stored row outside the
    model reports). It runs on the template's ITEMS rows and BAD_ROWS; IDs are SQLite's next rowid."""
    escaped = 'a"b\\c/dé\n\u0001\U0001F600'
    rows = [
        ("GET", "/items", None, {}, 200, '{"count":1003}', None),
        ("POST", "/items", '{"name":"tea","stock":5}', {}, 201, item(1004, "tea", 5), None),
        ("GET", "/items/1004", None, {}, 200, item(1004, "tea", 5), None),
        ("PUT", "/items/1004", '{"name":"coffee","stock":7}', {}, 200, item(1004, "coffee", 7), None),
        ("GET", "/items/1004", None, {}, 200, item(1004, "coffee", 7), None),
        ("DELETE", "/items/1004", None, {}, 200, '{"id":1004}', None),
        ("DELETE", "/items/1004", None, {}, 404, problem(404, "crud.no_such_item"), "crud.no_such_item"),
        ("GET", "/items/1000000", None, {}, 404, problem(404, "crud.no_such_item"), "crud.no_such_item"),
        ("PUT", "/items/1000000", '{"name":"x","stock":1}', {}, 404, problem(404, "crud.no_such_item"), "crud.no_such_item"),
        ("POST", "/items", '{"name":"a\\"b\\\\c/d\\u00e9\\n\\u0001\\ud83d\\ude00","stock":0}', {}, 201, item(1004, escaped, 0), None),
        ("GET", "/items/1004", None, {}, 200, item(1004, escaped, 0), None),
        ("POST", "/items", '{"name":"' + "\\u00e9" * 40 + '","stock":1000000}', {}, 201, item(1005, "é" * 40, 1000000), None),
        ("POST", "/items", ' {"stock":2 , "name" : "z"}\n', {}, 201, item(1006, "z", 2), None),
    ]
    refusals = [
        ('{"name":"a","stock":5,"x":1}', "codec.unknown_field"), ('{"x":1}', "codec.unknown_field"),
        ('{"name":"","stock":5}', "refinement.out_of_range"), ('{"name":"' + "x" * 41 + '","stock":1}', "refinement.out_of_range"),
        ('{"name":"a","stock":-1}', "refinement.out_of_range"), ('{"name":"a","stock":1000001}', "refinement.out_of_range"),
        ('{"name":"","stock":"a"}', "refinement.out_of_range"), ("nope", "codec.invalid"), ("[]", "codec.invalid"),
        ('{"stock":5}', "codec.invalid"), ('{"name":"a","stock":"5"}', "codec.invalid"), ('{"name":"a","stock":5.0}', "codec.invalid"),
        ('{"name":"a","stock":1e2}', "codec.invalid"), ('{"name":null,"stock":1}', "codec.invalid"),
    ]
    rows += [("POST", "/items", b, {}, 422, problem(422, c, "item"), c) for b, c in refusals]
    rows += [
        ("PUT", "/items/1", '{"name":"q","stock":3,"id":7}', {}, 422, problem(422, "codec.unknown_field", "item"), "codec.unknown_field"),
        ("GET", "/items/1", None, WRONG, 401, problem(401, "http.unauthorized"), "http.unauthorized"),
        ("GET", "/items/1", None, NONE, 401, problem(401, "http.unauthorized"), "http.unauthorized"),
        ("GET", "/items/0", None, {}, 404, problem(404, "http.not_found"), "http.not_found"),
        ("GET", "/items/abc", None, {}, 404, problem(404, "http.not_found"), "http.not_found"),
        ("GET", "/nothing", None, {}, 404, problem(404, "http.not_found"), "http.not_found"),
        ("PATCH", "/items/1", None, {}, 405, problem(405, "http.method_not_allowed"), "http.method_not_allowed"),
        ("DELETE", "/items", None, {}, 405, problem(405, "http.method_not_allowed"), "http.method_not_allowed"),
    ]
    rows += [("GET", f"/items/{i}", None, {}, 500, problem(500, "data.bad_row"), "data.bad_row") for i, *_ in BAD_ROWS]
    rows += [
        ("PUT", "/items/1001", '{"name":"a","stock":1}', {}, 500, problem(500, "data.bad_row"), "data.bad_row"),
        ("DELETE", "/items/1002", None, {}, 500, problem(500, "data.bad_row"), "data.bad_row"),
        ("GET", "/items", None, {}, 200, '{"count":1006}', None),
    ]
    details = {i: d for i, _, _, d in BAD_ROWS}
    out = []
    for method, path, body, headers, status, answer, failure in rows:
        unmatched = status == 405 or failure == "http.not_found"
        route = "unmatched" if unmatched else ("/items" if path == "/items" else "/items/{id}")
        x = {"method": method, "path": path, "body": body, "headers": headers, "status": status, "answer": answer,
             "route": route, "failure": failure}
        if status == 401:
            x["reason"] = "auth.missing" if headers.get("X-Api-Key", KEY) is None else "auth.unknown_key"
        if status == 405:
            x["allow"] = "GET, POST" if path == "/items" else "DELETE, GET, PUT"
        if status == 500:
            x["bad_row"] = details[int(path.rsplit("/", 1)[1])]
        out.append(x)
    return out


CONTRACT = contract_exchanges()


def exchange(port, method, path, body, headers):
    h = {"X-Api-Key": KEY}
    h.update(headers)
    h = {k: v for k, v in h.items() if v is not None}
    if body is not None:
        h["Content-Type"] = "application/json"
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=60)
    try:
        c.request(method, path, body=body.encode("utf-8") if body is not None else None, headers=h)
        r = c.getresponse()
        raw = r.read()
        return {"method": method, "path": path, "status": r.status, "headers": {k.lower(): v for k, v in r.getheaders()},
                "body": raw.decode("utf-8", "replace"), "utf8": raw.decode("utf-8", "replace").encode("utf-8") == raw}
    finally:
        c.close()


def check_answer(x, got):
    """The problems with one answer against the contract's exchange `x`: its request ID, status, content type, the
    headers a 401 and a 405 carry, and its body, byte for byte, once the request's ID is put in."""
    problems = []
    where = f"{x['method']} {x['path']}"
    rid = got["headers"].get("x-request-id") or ""
    if not REQUEST_ID.match(rid):
        problems.append(f"{where}: X-Request-Id {rid!r} is not 32 hexadecimal digits")
    if got["status"] != x["status"]:
        problems.append(f"{where}: status {got['status']}, expected {x['status']}")
    kind = "application/problem+json" if x["failure"] else "application/json"
    if got["headers"].get("content-type") != kind:
        problems.append(f"{where}: content type {got['headers'].get('content-type')!r}, expected {kind!r}")
    if x["status"] == 401 and got["headers"].get("www-authenticate") != "Bearer":
        problems.append(f"{where}: WWW-Authenticate {got['headers'].get('www-authenticate')!r}, expected 'Bearer'")
    if "allow" in x and got["headers"].get("allow") != x["allow"]:
        problems.append(f"{where}: Allow {got['headers'].get('allow')!r}, expected {x['allow']!r}")
    want = x["answer"].replace("{rid}", rid)
    if not got["utf8"] or got["body"] != want:
        problems.append(f"{where}: body {got['body'][:300]!r}, expected {want[:300]!r}")
    return problems


RECORD_KINDS = ("access", "log", "runtime-failure")
FLOOR = "floor"     # the responder that does no work (crud-floor): one more unit of every latency phase
# PHP's development server's one line of its own with `-q`, first on its standard error.
PHP_START = re.compile(r"^\[[A-Z][a-z]{2} [A-Z][a-z]{2} [ 0-9][0-9] [0-9]{2}:[0-9]{2}:[0-9]{2} [0-9]{4}\] PHP "
                       + re.escape(PINS["php"]) + r" Development Server \(http://127\.0\.0\.1:[0-9]+\) started$")
# `fortisc vm`'s report of the service when it stops, on its standard output: its head (the service, what it printed,
# which is nothing, and its trace, empty), then each runtime failure it reported, as text and as its record.
VM_HEAD = 3
VM_FAILURE = re.compile(r"^record: kind=runtime-failure; ")
VM_FAILURE_RECORD = "failure-record: "


def vm_head():
    return [f"=== {SERVICE}", "observed:", "trace:"]


def parse_output(name, out, err):
    """(records, problems) of a stopped server's output, read strictly, so that nothing it wrote is left unexamined:
    every line of its standard error is one JSON record of a known kind (RECORD_KINDS), except PHP's development
    server's start line, once, first; its standard output is empty, except the VM's report of the service (VM_HEAD's
    lines, then the runtime failures it repeats as `record:` and `failure-record:` lines); and the floor writes
    nothing at all. Any other line, malformed JSON, a value that is not an object or a record of another kind is a
    problem, never dropped. Blank lines are nothing."""
    records, problems = [], []

    def stray(stream, i, line, why):
        problems.append(f"{name}'s {stream} line {i + 1} {why}: {line[:200]!r}")

    for i, line in enumerate(err.splitlines()):
        line = line.rstrip()
        if not line:
            continue
        if name == FLOOR:
            stray("standard error", i, line, "is output, and the floor writes none")
            continue
        if name == "php" and i == 0 and PHP_START.match(line):
            continue
        try:
            r = json.loads(line)
        except ValueError:
            stray("standard error", i, line, "is not a JSON record")
            continue
        if not isinstance(r, dict) or r.get("kind") not in RECORD_KINDS:
            stray("standard error", i, line, "is not a record of a known kind")
            continue
        records.append(r)
    lines = [(i, l.rstrip()) for i, l in enumerate(out.splitlines()) if l.strip()]
    if name == "fortis-vm":
        if [l for _, l in lines[:VM_HEAD]] != vm_head():
            problems.append(f"the VM's report does not begin {vm_head()}: {[l for _, l in lines[:VM_HEAD]]}")
        for i, line in lines[VM_HEAD:]:
            if VM_FAILURE.match(line):
                continue
            if line.startswith(VM_FAILURE_RECORD):
                try:
                    r = json.loads(line[len(VM_FAILURE_RECORD):])
                except ValueError:
                    r = None
                if isinstance(r, dict) and r.get("kind") == "runtime-failure":
                    continue
            stray("standard output", i, line, "is not a line of the VM's report")
    else:
        for i, line in lines:
            stray("standard output", i, line, "is output, and it writes none there")
    return records, problems


ACCESS_KEYS = {"duration", "kind", "method", "request", "route", "rule", "status", "client", "scheme"}


def check_records(recs, exchanges, answers):
    """The problems with a server's records against the contract: exactly one readiness request's access record, then
    for each exchange, in order, the refusal's warning (for a 401) and one access record whose request ID is the
    answer's and whose fields are the exchange's; the runtime failures of the stored rows outside the model; and no
    other record (a log record that is not a refusal's warning is a difference)."""
    problems = []
    logs = [r for r in recs if r["kind"] == "log"]
    warnings = sum(1 for x in exchanges if "reason" in x)
    if len(logs) != warnings:
        problems.append(f"{len(logs)} log records, expected only the {warnings} refusals' warnings: {logs[:3]}")
    access = [r for r in recs if r["kind"] == "access"]
    by_id = {}
    for i, r in enumerate(recs):
        by_id.setdefault(r.get("request"), []).append((i, r))
    ids = [a["headers"].get("x-request-id") for a in answers]
    known = set(ids)
    extra = [r for r in access if r.get("request") not in known]
    if len(extra) != 1 or (extra[0].get("method"), extra[0].get("route"), extra[0].get("status")) != ("GET", "/items", 200):
        problems.append(f"expected one readiness record (GET /items 200) beside the contract's, found {extra[:3]}")
    last = -1
    for x, rid in zip(exchanges, ids):
        where = f"{x['method']} {x['path']}"
        mine = by_id.get(rid, [])
        acc = [(i, r) for i, r in mine if r["kind"] == "access"]
        if len(acc) != 1:
            problems.append(f"{where}: {len(acc)} access records with its request ID, expected 1")
            continue
        i, r = acc[0]
        keys = ACCESS_KEYS | ({"failure"} if x["failure"] else set())
        want = {"kind": "access", "method": x["method"], "request": rid, "route": x["route"], "rule": "PLAT-04-06",
                "status": x["status"], "client": "127.0.0.1", "scheme": "http"}
        if x["failure"]:
            want["failure"] = x["failure"]
        if set(r) != keys or any(r.get(k) != v for k, v in want.items()) or not DURATION.match(str(r.get("duration"))):
            problems.append(f"{where}: access record {json.dumps(r)[:300]}, expected the fields {want}")
        if "reason" in x:
            logs = [(j, q) for j, q in mine if q["kind"] == "log"]
            expected = {"fields": {"reason": x["reason"]}, "function": "host", "kind": "log", "level": "warn",
                        "message": "authentication refused", "request": rid, "route": x["route"], "rule": "LANG-13-04"}
            if len(logs) != 1 or logs[0][1] != expected or logs[0][0] > i:
                problems.append(f"{where}: expected the warning {expected} before its access record, found {logs}")
        if i <= last:
            problems.append(f"{where}: its access record is out of order")
        last = i
    failures = sorted((r.get("code"), r.get("rule"), (r.get("payload") or {}).get("detail")) for r in recs if r["kind"] == "runtime-failure")
    expected = sorted(("refinement.out_of_range", "LANG-10-06", x["bad_row"]) for x in exchanges if "bad_row" in x)
    if failures != expected:
        problems.append(f"runtime-failure records {failures}, expected {expected}")
    return problems


LABEL = re.compile(r'(\w+)="((?:[^"\\]|\\.)*)"')
DB = "db_client_operation_duration_seconds"


def labels_of(series):
    """The labels of a series (`name{a="x",b="y"}`) as a dict."""
    return dict(LABEL.findall(series[series.find("{"):])) if "{" in series else {}


def metric_values(text, startup=None):
    """{series: value} of a Prometheus exposition, and its normalised form: every line, with the values that measure
    time (a histogram's sum and its finite buckets) replaced, and the database operations an implementation makes
    when it starts (`startup`, {(operation, collection): count}) taken out of the database histogram's counts (a
    series they alone made is left out), so that two services' per-request series and counts compare line for line."""
    values, lines = {}, []
    for line in (text or "").splitlines():
        if line.startswith("#") or not line.strip():
            lines.append((line, None, None))
            continue
        series, _, value = line.rpartition(" ")
        values[series] = value
        lines.append((line, series, value))
    startup = startup or {}
    left = {}
    for series, value in values.items():
        if series.startswith(DB + "_count{"):
            l = labels_of(series)
            left[(l.get("operation"), l.get("collection"))] = int(value) - startup.get((l.get("operation"), l.get("collection")), 0)
    shown = []
    for line, series, value in lines:
        if series is None:
            shown.append(line)
            continue
        timed = "_sum{" in series or ("_bucket{" in series and 'le="+Inf"' not in series)
        if series.startswith(DB):
            l = labels_of(series)
            n = left.get((l.get("operation"), l.get("collection")))
            if n == 0:
                continue
            if not timed and n is not None:
                value = str(n)
        shown.append(f"{series} {'<time>' if timed else value}")
    return values, shown


def expected_requests(exchanges, readiness=1):
    """`http_requests_total` and `http_request_failures_total` as the contract's requests and the readiness request
    leave them."""
    requests, failures = {"GET /items 200": readiness}, {}
    for x in exchanges:
        k = f"{x['method']} {x['route']} {x['status']}"
        requests[k] = requests.get(k, 0) + 1
        if x["failure"]:
            f = f"{x['route']} {x['failure']}"
            failures[f] = failures.get(f, 0) + 1
    return requests, failures


def counted(values):
    """The request and failure counters of an exposition, keyed as `expected_requests` keys them."""
    requests, failures = {}, {}
    for series, value in values.items():
        m = re.match(r'^http_requests_total\{method="([^"]*)",route="([^"]*)",status="([^"]*)"\}$', series)
        if m:
            requests[f"{m.group(1)} {m.group(2)} {m.group(3)}"] = int(value)
        m = re.match(r'^http_request_failures_total\{route="([^"]*)",code="([^"]*)"\}$', series)
        if m:
            failures[f"{m.group(1)} {m.group(2)}"] = int(value)
    return requests, failures


def check_metrics(text, exchanges):
    """The problems with a metrics file after the contract: its request and failure counts must be the contract's,
    and no request may still be in flight."""
    if text is None:
        return ["no metrics file was written when the service stopped"]
    values, _ = metric_values(text)
    problems = []
    want = expected_requests(exchanges)
    got = counted(values)
    if got != want:
        problems.append(f"request metrics {got}, expected {want}")
    flying = {s: v for s, v in values.items() if s.startswith("http_requests_in_flight") and v != "0"}
    if flying:
        problems.append(f"requests still in flight: {flying}")
    return problems


def histogram_counts(values, name, keys):
    """{(label values, in `keys` order): count} of a histogram's `_count` series."""
    out = {}
    for series, value in values.items():
        if series.startswith(name + "_count{"):
            l = labels_of(series)
            out[tuple(l.get(k) for k in keys)] = int(value)
    return out


# ---- the plan --------------------------------------------------------------------------------------------------

MASK = (1 << 64) - 1


def splitmix(state):
    """splitmix64's next state and output, as crud-load's `SplitMix::next`."""
    state = (state + 0x9E3779B97F4A7C15) & MASK
    z = state
    z = ((z ^ (z >> 30)) * 0xBF58476D1CE4E5B9) & MASK
    z = ((z ^ (z >> 27)) * 0x94D049BB133111EB) & MASK
    return state, z ^ (z >> 31)


def parse_mix(text=MIX):
    """{kind: percentage} of a mix like MIX, in KINDS order."""
    out = dict.fromkeys(KINDS, 0)
    for part in text.split(","):
        k, _, v = part.partition("=")
        out[k] = int(v)
    return out


def planned(seed, clients, warmup, requests, mix=MIX):
    """What a phase's plan sends, replayed here as crud-load draws it (client `c` seeded with `seed + c`; four draws a
    request: the kind, the target, the name and the stock; a delete takes the client's oldest created item, and with
    none becomes a create): {'all': {kind: count}, 'measured': {kind: count}}, the warm-up in 'all' only. Every
    request must succeed, so this is what the service must have answered, whatever the generator reports."""
    weights = parse_mix(mix)
    every, measured = dict.fromkeys(KINDS, 0), dict.fromkeys(KINDS, 0)
    for c in range(clients):
        state, created = (seed + c) & MASK, 0
        for i in range(warmup + requests):
            state, roll = splitmix(state)
            roll, acc, kind = roll % 100, 0, "read"
            for k in KINDS:
                acc += weights[k]
                if roll < acc:
                    kind = k
                    break
            for _ in range(3):
                state, _ = splitmix(state)
            if kind == "delete":
                if created:
                    created -= 1
                else:
                    kind = "create"
            if kind == "create":
                created += 1
            every[kind] += 1
            if i >= warmup:
                measured[kind] += 1
    return {"all": every, "measured": measured}


def expected_answers(plan, readiness=1):
    """{(method, route, status): count} of the access records a unit's plan and its readiness request leave."""
    out = collections.Counter({("GET", "/items", 200): readiness})
    for kind, n in plan["all"].items():
        if n:
            out[ANSWERS[kind]] += n
    return out


def expected_operations(plan, startup, readiness=1):
    """{(operation, collection): count} of the database histogram after a unit: the operations each planned request
    and the readiness request (a count) make, and the implementation's own at its start."""
    out = collections.Counter(startup)
    for kind, n in list(plan["all"].items()) + [("count", readiness)]:
        for op in OPERATIONS[kind]:
            out[op] += n
    return +out


LOAD_SCHEMA = "crud-load/v4"
LATENCY_KEYS = ("count", "min", "p50", "p90", "p95", "p99", "p999", "max", "mean")
GENERATOR_KEYS = ("window_s", "busiest_thread_share", "cpu_s")
GENERATOR_COUNTS = ("threads_ran", "threads_observed", "threads_lost")


def number(v, integer=False):
    """Whether `v` is a finite number (an integer when `integer`), never a boolean or a missing value."""
    if isinstance(v, bool):
        return False
    if integer:
        return isinstance(v, int)
    return isinstance(v, (int, float)) and math.isfinite(v)


def latency_problems(where, stats, count):
    """What a latency summary of the generator's (`stats_json`) lacks: every field a non-negative integer, `count`
    samples, its percentiles in order, and a positive median when it has samples."""
    if not isinstance(stats, dict):
        return [f"the load generator reports no {where} latencies"]
    bad = [k for k in LATENCY_KEYS if not number(stats.get(k), integer=True) or stats[k] < 0]
    if bad:
        return [f"the load generator's {where} latencies lack {', '.join(bad)}: {json.dumps(stats)[:200]}"]
    problems = []
    if stats["count"] != count:
        problems.append(f"the load generator reports {stats['count']} {where} samples, the plan {count}")
    ranks = [stats[k] for k in ("min", "p50", "p90", "p95", "p99", "p999", "max")]
    if count and (ranks != sorted(ranks) or stats["p50"] <= 0):
        problems.append(f"the load generator's {where} latencies are out of order or not positive: {json.dumps(stats)[:200]}")
    return problems


def generator_problems(res, phase, seed, plan):
    """What the load generator's report says that the phase and its plan do not, or does not say at all. Missing or
    unrecognised evidence is a problem, never a pass: the report must be crud-load's (LOAD_SCHEMA) and give its
    parameters, the requests sent and measured, the creates and deletes, no unexpected answer, error or reconnect;
    every measured answer's status (201 for the planned creates, 200 for the rest); latencies overall and for each
    kind with the planned number of samples, in order and positive; a positive throughput that is the measured
    requests over a positive elapsed time; the warm-up's drift; and the generator's CPU over its measured window."""
    if not isinstance(res, dict) or res.get("schema") != LOAD_SCHEMA:
        return [f"the load generator's report has the schema {(res or {}).get('schema')!r}, not {LOAD_SCHEMA!r}"]
    _, connection, clients, warmup, requests = phase
    measured = clients * requests
    want = {"seed": seed, "items": ITEMS, "connection": connection, "concurrency": clients, "warmup_per_client": warmup,
            "requests_per_client": requests, "mix": parse_mix(), "sent": clients * (warmup + requests),
            "measured": measured, "created": plan["all"]["create"], "deleted": plan["all"]["delete"],
            "unexpected": 0, "errors": 0, "reconnects": 0}
    problems = [f"the load generator reports {k} {res.get(k)!r}, the plan {v!r}" for k, v in want.items()
                if type(res.get(k)) is not type(v) or res.get(k) != v]
    statuses = {s: n for s, n in (("201", plan["measured"]["create"]), ("200", measured - plan["measured"]["create"])) if n}
    if res.get("statuses") != statuses:
        problems.append(f"the load generator's statuses are {res.get('statuses')!r}, the plan {statuses}")
    problems += latency_problems("overall", res.get("latency_ns"), measured)
    by_kind = res.get("by_kind")
    if not isinstance(by_kind, dict) or set(by_kind) != set(KINDS):
        problems.append(f"the load generator's kinds are {sorted(by_kind) if isinstance(by_kind, dict) else by_kind!r}, not {list(KINDS)}")
    else:
        for k in KINDS:
            problems += latency_problems(k, by_kind[k], plan["measured"][k])
    elapsed, rps = res.get("elapsed_s"), res.get("throughput_rps")
    if not (number(elapsed) and elapsed > 0 and number(rps) and rps > 0):
        problems.append(f"the load generator reports elapsed {elapsed!r} s and throughput {rps!r}, not positive figures")
    elif abs(rps * elapsed - measured) > max(1.0, measured / 1000):
        problems.append(f"the load generator's throughput {rps} over {elapsed} s is not its {measured} measured requests")
    drift = res.get("drift")
    if not isinstance(drift, dict) or not all(number(drift.get(k), integer=True) and drift[k] > 0
                                              for k in ("first_tenth_p50", "last_tenth_p50")):
        problems.append(f"the load generator reports no warm-up drift: {drift!r}")
    problems += cpu_problems(res.get("generator"))
    if not isinstance(res.get("examples"), list):
        problems.append("the load generator's report has no examples list")
    return problems


def cpu_problems(generator):
    """What the load generator's CPU observation over its measured window lacks (Codex's fourth review: missing thread
    readings became zero CPU, a zero busiest-thread share and no threads, and passed). It must have been read whole
    (`invalid` says why it was not): a positive window, a positive CPU time and busiest-thread share (thousands of
    requests use some), at least one thread that ran among those observed, and no thread lost between the window's two
    readings, whose CPU would then be unknown."""
    if not isinstance(generator, dict):
        return [f"the load generator reports no CPU over its measured window: {generator!r}"]
    if "invalid" in generator:
        return [f"the load generator's CPU over its measured window could not be read: {generator['invalid']!r}"]
    bad = [k for k in GENERATOR_KEYS if not number(generator.get(k)) or generator[k] <= 0]
    bad += [k for k in GENERATOR_COUNTS if not number(generator.get(k), integer=True) or generator[k] < 0]
    if bad:
        return [f"the load generator's CPU over its measured window lacks {', '.join(bad)}: {json.dumps(generator)[:200]}"]
    if not 1 <= generator["threads_ran"] <= generator["threads_observed"] or generator["threads_lost"]:
        return [f"the load generator observed {generator['threads_observed']} threads, {generator['threads_ran']} of which ran "
                f"and {generator['threads_lost']} of which were lost in its measured window: incomplete"]
    return []


def planned_writes(plan):
    """The requests of a plan that write the database (its creates, updates and deletes, the warm-up's included)."""
    return sum(plan["all"][k] for k in ("create", "update", "delete"))


def record_problems(recs, plan):
    """What a unit's records say that its plan does not: one access record of the host's shape (exactly its fields,
    rule, client and scheme, a request ID of its own, an exact duration) for each planned request and the readiness
    request, with their methods, routes and statuses, and no other record."""
    problems = []
    others = [r for r in recs if r["kind"] != "access"]
    if others:
        problems.append(f"{len(others)} records other than access records, the first {json.dumps(others[0])[:200]}")
    access = [r for r in recs if r["kind"] == "access"]
    shape = [r for r in access if set(r) != ACCESS_KEYS or r.get("rule") != "PLAT-04-06" or r.get("client") != "127.0.0.1"
             or r.get("scheme") != "http" or not REQUEST_ID.match(str(r.get("request")))
             or not DURATION.match(str(r.get("duration")))]
    if shape:
        problems.append(f"{len(shape)} access records are not of the host's shape, the first {json.dumps(shape[0])[:200]}")
    ids = [r.get("request") for r in access]
    if len(set(ids)) != len(ids):
        problems.append(f"{len(ids) - len(set(ids))} access records repeat a request ID")
    got = collections.Counter((r.get("method"), r.get("route"), r.get("status")) for r in access)
    want = expected_answers(plan)
    if got != want:
        problems.append(f"access records {sorted(got.items())}, expected {sorted(want.items())}")
    return problems


def metric_problems(text, plan, startup):
    """What a unit's metrics file says that its plan does not: the requests by method, route and status, no failure,
    none in flight, the request-duration histogram's counts, and the database histogram's counts (`startup`, the
    operations the implementation makes when it starts, included)."""
    if text is None:
        return ["no metrics file was written when the service stopped"]
    values, _ = metric_values(text)
    problems = []
    answers = expected_answers(plan)
    requests, failures = counted(values)
    want = {f"{m} {r} {s}": n for (m, r, s), n in answers.items()}
    if requests != want:
        problems.append(f"the metrics count the requests {requests}, the plan {want}")
    if failures:
        problems.append(f"the metrics count failures {failures}")
    flying = {s: v for s, v in values.items() if s.startswith("http_requests_in_flight") and v != "0"}
    if flying or not any(s.startswith("http_requests_in_flight") for s in values):
        problems.append(f"the in-flight gauge is {flying or 'missing'}, expected 0 for every route")
    durations = collections.Counter()
    for (m, r, _), n in answers.items():
        durations[(m, r)] += n
    got = histogram_counts(values, "http_request_duration_seconds", ("method", "route"))
    if got != dict(durations):
        problems.append(f"the request-duration histogram counts {got}, the plan {dict(durations)}")
    got = histogram_counts(values, DB, ("operation", "collection"))
    want = dict(expected_operations(plan, startup))
    if got != want:
        problems.append(f"the database histogram counts {got}, the plan {want}")
    return problems


def differences(reference, other):
    """The lines where `other`'s normalised metrics differ from the reference's."""
    a, b = reference or [], other or []
    if a == b:
        return []
    n = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    return [{"metrics": "differ", "first": n, "fortis": a[n:n + 3], "other": b[n:n + 3], "lines": [len(a), len(b)]}]


# ---- statistics and verdicts ---------------------------------------------------------------------------------------

def ratio_ci(pairs, reps=2000, seed=0):
    """A 95% interval of median(subject) / median(baseline) over (subject, baseline) round pairs, resampling whole
    rounds: the nearest-rank 2.5th and 97.5th percentiles of the resampled ratios (ranks 50 and 1950 of 2,000)."""
    rnd = random.Random(seed)
    rs = []
    for _ in range(reps):
        sample = rnd.choices(pairs, k=len(pairs))
        rs.append(statistics.median(s for s, _ in sample) / statistics.median(b for _, b in sample))
    return nearest_ranks(sorted(rs))


def nearest_ranks(ordered):
    """The nearest-rank 2.5th and 97.5th percentiles of ordered values: ranks ceil(0.025 n) and ceil(0.975 n)."""
    n = len(ordered)
    return ordered[max(1, -(-25 * n // 1000)) - 1], ordered[max(1, -(-975 * n // 1000)) - 1]


def verdict(ratio, interval, budget, direction):
    """'met' when the ratio and the interval's far end keep the budget ('at most' for a latency ratio, 'at least' for
    a throughput ratio), 'inconclusive' when only the ratio does (the interval straddles the budget, so the
    confidence the rule asks for is missing), and 'not met' otherwise."""
    lo, hi = interval
    keeps = (lambda x: x <= budget) if direction == "at most" else (lambda x: x >= budget)
    far = hi if direction == "at most" else lo
    if keeps(ratio) and keeps(far):
        return "met"
    if keeps(ratio):
        return f"inconclusive (interval straddles {budget})"
    return "not met"


def position(ratio, interval, budget, direction):
    """Where one reading of a ratio falls against its budget: 'keeps' when the ratio and the interval's far end keep
    it, 'misses' when the ratio and the interval's near end miss it (the whole interval is beyond it), and 'straddles'
    otherwise (the interval crosses the budget)."""
    lo, hi = interval
    keeps = (lambda x: x <= budget) if direction == "at most" else (lambda x: x >= budget)
    near, far = (lo, hi) if direction == "at most" else (hi, lo)
    if keeps(ratio) and keeps(far):
        return "keeps"
    if not keeps(ratio) and not keeps(near):
        return "misses"
    return "straddles"


def readings_verdict(end_to_end, adjusted, budget, direction):
    """A latency figure's verdict from its two readings (X-1270, the integrator's decision after the fourth reviews):
    the end-to-end ratio, which is judged, and the ratio less the floor (and, for PHP, less its registry's cost), a
    diagnostic that can only withhold a verdict. Each is (ratio, interval). 'Met' when both keep the budget, 'not met'
    when both miss it, and 'inconclusive' when their ratios fall on different sides of it, when either's interval
    crosses it, or when the adjusted reading cannot be formed (None): no unvalidated subtraction can then make a
    verdict, and the floor cannot hide a miss as 'met'."""
    if adjusted is None:
        return "inconclusive (the reading less the floor cannot be formed)"
    keeps = (lambda x: x <= budget) if direction == "at most" else (lambda x: x >= budget)
    if keeps(end_to_end[0]) != keeps(adjusted[0]):
        return f"inconclusive (the end-to-end and adjusted readings fall on different sides of {budget})"
    sides = {position(r, i, budget, direction) for r, i in (end_to_end, adjusted)}
    if sides == {"keeps"}:
        return "met"
    if sides == {"misses"}:
        return "not met"
    return f"inconclusive (an interval straddles {budget})"


def reading(pairs):
    """One reading of a figure over paired (subject, baseline) rounds: each side's median over rounds, their ratio
    and its 95% interval (`ratio_ci`), with the unrounded (ratio, interval) the verdict uses; None when a figure is
    not positive."""
    if not pairs or not all(s > 0 and b > 0 for s, b in pairs):
        return None
    sm, bm = statistics.median(s for s, _ in pairs), statistics.median(b for _, b in pairs)
    interval = ratio_ci(pairs)
    return {"subject_median": sm, "baseline_median": bm, "ratio": round(sm / bm, 4),
            "ratio_ci95": [round(interval[0], 4), round(interval[1], 4)], "exact": (sm / bm, interval)}


def compare(subject_rounds, baseline_rounds, budget, direction, label=None, planned=None, floor=None, less=0.0):
    """The comparison of one figure over paired rounds: each side's median, the ratio and its interval, the verdict.
    The judged reading is end to end: each side's figure as it was measured, PHP's with its registry (X-1270). A
    latency figure (`floor` given) has a second reading beside it, `adjusted`: each round's figure less that round's
    floor (the generator's own work and the loopback round trip, against a responder that does no work), the
    baseline's also less `less` (PHP's registry's measured cost). Neither subtraction is a validated estimate (Codex's
    fourth review), so the adjusted reading only withholds a verdict (`readings_verdict`); a throughput figure has one
    reading (`verdict`). Every planned round of both sides, and of the floor, must be there; otherwise nothing is
    judged, and what there is stays as a diagnostic. `label` replaces the verdict (a smoke run or a calibration judges
    nothing)."""
    planned = len(subject_rounds) if planned is None else planned
    floors = list(floor) if floor is not None else [0.0] * len(subject_rounds)
    rounds = [(s, b, f) for s, b, f in zip(subject_rounds, baseline_rounds, floors)
              if s is not None and b is not None and f is not None]
    complete = (len(subject_rounds) == planned and len(baseline_rounds) == planned and len(floors) == planned
                and len(rounds) == planned and planned > 0)
    out = {"rounds": len(rounds), "rounds_planned": planned, "budget": budget, "direction": direction,
           "reading": "end to end"}
    judged = reading([(s, b) for s, b, _ in rounds])
    if judged:
        out.update({k: v for k, v in judged.items() if k != "exact"})
    adjusted = None
    if floor is not None:
        adjusted = reading([(s - f, b - less - f) for s, b, f in rounds])
        out["adjusted"] = {"floor_median": statistics.median(f for *_, f in rounds) if rounds else None,
                           "baseline_less": less,
                           **({k: v for k, v in adjusted.items() if k != "exact"} if adjusted
                              else {"why": "a figure is not above the floor" + (" and the registry's cost" if less else "")})}
    if not complete:
        out["verdict"] = "not run"
        out["why"] = f"incomplete: {len(rounds)} of {planned} rounds have both sides' figures" + (" and the floor's" if floor is not None else "")
    elif not judged:
        out["verdict"] = "not run"
        out["why"] = "a figure is not positive"
    elif label:
        out["verdict"] = label
    elif floor is not None:
        out["verdict"] = readings_verdict(judged["exact"], adjusted and adjusted["exact"], budget, direction)
    else:
        out["verdict"] = verdict(*judged["exact"], budget, direction)
    return out


def combined(verdicts, label=None):
    """A criterion's verdict from its figures': not run when any is, not met when any is, inconclusive when any is,
    and met only when every one is."""
    if not verdicts or any(v == "not run" for v in verdicts):
        return "not run"
    if label:
        return label
    if any(v == "not met" for v in verdicts):
        return "not met"
    if any(v.startswith("inconclusive") for v in verdicts):
        return "inconclusive"
    return "met"


# ---- the machine ---------------------------------------------------------------------------------------------------

def cpu_halves():
    """Two disjoint CPU sets, each holding half the physical cores with their SMT siblings: the server's and the load
    generator's. Falls back to an even split of the CPUs this process may use."""
    allowed = sorted(os.sched_getaffinity(0))
    cores, seen = [], set()
    for cpu in allowed:
        if cpu in seen:
            continue
        try:
            with open(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list", encoding="utf-8") as f:
                text = f.read()
            group = sorted(c for c in parse_cpu_list(text) if c in allowed)
        except OSError:
            group = [cpu]
        seen.update(group)
        cores.append(group)
    half = max(1, len(cores) // 2)
    server = sorted(c for g in cores[:half] for c in g)
    load = sorted(c for g in cores[half:] for c in g) or server
    return server, load


def parse_cpu_list(text):
    """'0,16' or '0-3,8' as a list of CPU numbers."""
    out = []
    for part in text.strip().split(","):
        if "-" in part:
            a, b = part.split("-")
            out.extend(range(int(a), int(b) + 1))
        elif part:
            out.append(int(part))
    return out


def half_set(cpus):
    """The first half of a CPU set's physical cores with their SMT siblings (the calibration's generator set)."""
    allowed = set(cpus)
    cores, seen = [], set()
    for cpu in sorted(cpus):
        if cpu in seen:
            continue
        group = sorted(c for c in parse_cpu_list(read_text(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list", str(cpu)))
                       if c in allowed) or [cpu]
        seen.update(group)
        cores.append(group)
    return sorted(c for g in cores[:max(1, len(cores) // 2)] for c in g)


BUSY_FIELDS = (0, 1, 2, 5, 6, 7)    # /proc/stat's user, nice, system, irq, softirq and steal
IOWAIT_FIELDS = (4,)


def stat_row(line):
    """A /proc/stat CPU row's eight counters (user, nice, system, idle, iowait, irq, softirq, steal), or None when it
    does not have eight non-negative integers: unknown, never zeros (Codex's fourth review)."""
    parts = line.split()[1:9]
    if len(parts) != 8 or not all(p.isascii() and p.isdigit() for p in parts):
        return None
    return [int(p) for p in parts]


def busy_seconds(stat_line):
    """Seconds every CPU spent busy (user, nice, system, irq, softirq, steal), from /proc/stat's first line; None when
    the line is malformed."""
    return row_seconds(stat_row(stat_line), BUSY_FIELDS)


def rise(before, after, fields=None):
    """How much a raw cumulative counter grew between two readings: a number, or a row of them (only its `fields` when
    given), summed. None when either reading is unknown or any part of it went backwards: such a counter never
    decreases, so a regression is an invalid reading, never a negative figure or a zero (Codex's fifth review, B2)."""
    if before is None or after is None:
        return None
    if not isinstance(before, (list, tuple)):
        before, after = (before,), (after,)
    if not isinstance(after, (list, tuple)) or len(before) != len(after):
        return None
    parts = [after[i] - before[i] for i in (range(len(before)) if fields is None else fields)]
    return None if any(p < 0 for p in parts) else sum(parts)


def cpu_rises(before, after):
    """({row: busy seconds it gained}, [rows that went backwards]) for every /proc/stat CPU row of two readings
    (`cpu_lines`): the machine's `cpu` row and each CPU's. A row missing or malformed in either reading, or with a busy
    counter that went backwards, gains None."""
    rises, regressed = {}, []
    for k in sorted(set(before or {}) | set(after or {})):
        a, b = (before or {}).get(k), (after or {}).get(k)
        r = rise(a, b, BUSY_FIELDS)
        if r is None and a is not None and b is not None:
            regressed.append(k)
        rises[k] = None if r is None else r / CLK_TCK
    return rises, regressed


def machine_busy(rises):
    """The busy seconds every CPU gained (the `cpu` row's), only when that row and every CPU's own row rose: the
    machine's row is the kernel's sum of theirs, so one CPU's regression makes it invalid too. None otherwise."""
    if "cpu" not in rises or any(v is None for v in rises.values()):
        return None
    return rises["cpu"]


def set_busy(rises, cpus):
    """The busy seconds a CPU set gained; None when the set is empty or any of its rows did not rise."""
    rows = [rises.get(f"cpu{c}") for c in cpus]
    return None if not rows or any(r is None for r in rows) else sum(rows)


def cpu_lines(stat_text):
    """{'cpu': fields, 'cpu0': fields, ...} of /proc/stat: user, nice, system, idle, iowait, irq, softirq, steal. A
    malformed row is None; a missing one is absent; neither is ever zeros."""
    out = {}
    for line in stat_text.splitlines():
        parts = line.split()
        if parts and parts[0].startswith("cpu"):
            out[parts[0]] = stat_row(line)
    return out


def row_seconds(row, fields):
    """The seconds of a CPU row's `fields`; None when the row is unknown."""
    return None if row is None else sum(row[i] for i in fields) / CLK_TCK


def work_seconds(lines, cpus):
    """Seconds the CPUs `cpus` were busy (user, nice, system, irq, softirq and steal time, as `busy_seconds` counts
    every CPU), so that interrupt work on a set counts there too; None when the set is empty or any of its rows is
    missing or malformed: an incomplete observation is unknown, never a smaller figure."""
    rows = [lines.get(f"cpu{c}") for c in cpus]
    if not rows or any(r is None for r in rows):
        return None
    return sum(row_seconds(r, BUSY_FIELDS) for r in rows)


def process_ticks(stat_text):
    """A process's user and system clock ticks (its threads') from /proc/PID/stat: its two raw cumulative counters,
    which `rise` checks one by one. None when the text is missing or malformed."""
    try:
        rest = stat_text[stat_text.rindex(")") + 2:].split()
        utime, stime = rest[11], rest[12]
    except (ValueError, IndexError, AttributeError):
        return None
    return (int(utime), int(stime)) if all(x.isascii() and x.isdigit() for x in (utime, stime)) else None


def process_seconds(stat_text):
    """A process's CPU seconds (its threads' user and system time) from /proc/PID/stat; None when the text is missing
    or malformed."""
    ticks = process_ticks(stat_text)
    return None if ticks is None else sum(ticks) / CLK_TCK


def read_text(path, default=""):
    try:
        with open(path, encoding="utf-8") as f:
            return f.read()
    except OSError:
        return default


def file_bytes(*paths):
    """The files' sizes, summed; None when one cannot be read."""
    try:
        return sum(os.path.getsize(p) for p in paths)
    except OSError:
        return None


def unit_output_bytes(directory):
    """The sizes of the files a unit wrote in its directory beside its database (the server's output and metrics, the
    generator's report, PHP's metrics writer's output), summed; None when the directory cannot be read."""
    try:
        return file_bytes(*[e.path for e in os.scandir(directory) if e.is_file(follow_symlinks=False)])
    except OSError:
        return None


def device_of(path):
    """The block device (its name in /sys/class/block) of the file system that holds `path`."""
    best = ("", "")
    for line in read_text("/proc/mounts").splitlines():
        parts = line.split()
        if len(parts) >= 2 and os.path.abspath(path).startswith(parts[1]) and len(parts[1]) > len(best[0]):
            best = (parts[1], parts[0])
    return os.path.basename(best[1]) if best[1].startswith("/dev/") else None


def whole_disk(part, sys_block="/sys/class/block"):
    """The whole disk a block device (its name in /sys/class/block) is on: a partition's disk, or the device itself;
    None when it cannot be found."""
    if not part or not os.path.exists(os.path.join(sys_block, part)):
        return None
    real = os.path.realpath(os.path.join(sys_block, part))
    return os.path.basename(os.path.dirname(real)) if os.path.exists(os.path.join(real, "partition")) else part


def disk_of(path, sys_block="/sys/class/block"):
    """The whole disk under the file system that holds `path` (its name in /sys/class/block): a partition's disk, so
    that every partition's traffic on it counts; None when it cannot be found."""
    return whole_disk(device_of(path), sys_block)


def disk_identity(path=WORK, sys_block="/sys/class/block"):
    """Which disk the work is on (X-1272), for the step's evidence: the disk's name, model, firmware and size (from
    /sys/class/block, readable without root; not its serial numbers, which the evidence would publish), the partition
    that holds `path`, and every mount point and swap area on that disk, so that a reader sees whether the run had the
    disk to itself (the dedicated set-up the preregistration recommends) or shared it (as with /home)."""
    disk = disk_of(path, sys_block)
    if not disk:
        return {"disk": None, "why": f"the disk under {rel(path)} cannot be found"}
    base = os.path.join(sys_block, disk)

    def field(*p):
        return read_text(os.path.join(base, *p)).strip() or None
    on_disk = lambda source: source.startswith("/dev/") and whole_disk(os.path.basename(source), sys_block) == disk  # noqa: E731
    mounts = sorted({parts[1] for parts in (l.split() for l in read_text("/proc/mounts").splitlines())
                     if len(parts) >= 2 and on_disk(parts[0])})
    swaps = sorted(parts[0] for parts in (l.split() for l in read_text("/proc/swaps").splitlines()[1:])
                   if parts and on_disk(parts[0]))
    size = field("size") or ""
    return {"disk": disk, "partition": device_of(path), "model": field("device", "model"),
            "firmware": field("device", "firmware_rev"), "bytes": int(size) * 512 if size.isdigit() else None,
            "mounts": mounts, "swaps": swaps}


def device_counters(name):
    """(bytes read, bytes written, milliseconds busy) of a block device, from /sys/class/block/NAME/stat: everything
    the device did, for every process and kernel thread, whether or not it has exited. None when they cannot be read,
    which is unknown, never zero."""
    try:
        v = [int(x) for x in read_text(f"/sys/class/block/{name}/stat", "").split()] if name else []
    except ValueError:
        return None
    return (v[2] * 512, v[6] * 512, v[9]) if len(v) >= 10 else None


def storage_delta(disk, before, after, seconds):
    """The work disk's traffic between two `device_counters` readings over `seconds`: `judged` only when both were
    read."""
    if before is None or after is None or seconds <= 0:
        return {"disk": disk, "judged": False, "why": f"the work disk {disk!r}'s counters cannot be read"}
    read, written, ms = (b - a for a, b in zip(before, after))
    if min(read, written, ms) < 0:
        return {"disk": disk, "judged": False, "why": f"the work disk {disk!r}'s counters went backwards: {before} then {after}"}
    return {"disk": disk, "judged": True, "seconds": round(seconds, 3), "read_bytes": read, "written_bytes": written,
            "busy_ms": ms, "bytes_per_s": round((read + written) / seconds)}


def idle_window(disk, seconds=IDLE_S):
    """The work disk's traffic over `seconds` in which the apparatus does nothing (after settling, before a unit's
    server starts, and after a run's last unit): every byte of it is another process's or the kernel's, whoever did
    it and whether or not it has since exited, so the disk is in the apparatus's exclusive use when it is at most
    QUIET_IO_BPS a second."""
    before, started = device_counters(disk), time.monotonic()
    time.sleep(seconds)
    after = device_counters(disk)
    return storage_delta(disk, before, after, time.monotonic() - started)


# Attribution (X-1272; Codex's sixth review: exclusive use of the work disk was a stated precondition, not evidence).
# The apparatus counts its own storage traffic directly, and whatever else the work disk moves in a unit's window,
# beyond the writeback tolerance, is someone else's.
IO_FIELDS = ("read_bytes", "write_bytes", "cancelled_write_bytes")


def proc_io(pid="self"):
    """A process's storage counters from /proc/PID/io: the bytes it caused to be read from storage, the bytes it
    dirtied for writing and the bytes it cancelled before they were written, its threads' and those of every child it
    has reaped (the kernel folds a reaped child's counters into its parent's). They count the process's traffic on every
    device. None when they cannot be read or are malformed: unknown, never zero."""
    found = {}
    for line in read_text(f"/proc/{pid}/io").splitlines():
        key, _, value = line.partition(":")
        if key.strip() in IO_FIELDS:
            value = value.strip()
            if not (value.isascii() and value.isdigit()):
                return None
            found[key.strip()] = int(value)
    return found if len(found) == len(IO_FIELDS) else None


def live_children(pid=None):
    """The processes whose parent is `pid` (this runner), running or exited and not yet reaped, from
    /proc/PID/task/*/children; None when no thread's list can be read: unknown, never none."""
    pid = os.getpid() if pid is None else pid
    lists = [text for text in (read_text(p, None) for p in sorted(glob.glob(f"/proc/{pid}/task/*/children")))
             if text is not None]
    return sorted({int(x) for text in lists for x in text.split() if x.isdigit()}) if lists else None


def exited(proc, seconds=0.0):
    """Whether `proc` has exited, waiting at most `seconds`, without reaping it, so that its counters can still be
    read. It sleeps on the process's pidfd where this Python has `os.pidfd_open`, and otherwise between checks a few
    milliseconds apart (at most 20 ms), never spinning on the load generator's CPUs, where this runner is pinned while
    units run."""
    if proc.returncode is not None:
        return True
    deadline, nap = time.monotonic() + seconds, 0.001
    while True:
        try:
            if os.waitid(os.P_PID, proc.pid, os.WEXITED | os.WNOWAIT | os.WNOHANG) is not None:
                return True
        except ChildProcessError:
            return True
        left = deadline - time.monotonic()
        if left <= 0:
            return False
        try:
            fd = os.pidfd_open(proc.pid)
        except (AttributeError, OSError):
            time.sleep(min(left, nap))
            nap = min(nap * 2, 0.02)
            continue
        try:
            select.select([fd], [], [], left)
        finally:
            os.close(fd)


def reap(proc, seconds, window=None, name=None):
    """Waits at most `seconds` for `proc` to exit and reaps it: its exit status; None, and not reaped, when it has not
    exited. Before it is reaped, a unit's `window` reads its own storage counters, which reaping folds into the runner's,
    so a process that exits in the middle of a unit counts as the apparatus's all the same (X-1272)."""
    if not exited(proc, seconds):
        return None
    if window is not None and proc.returncode is None:
        window.reaped(name or os.path.basename(str(proc.args[0])), proc.pid)
    return proc.wait()


def own_traffic(before, after, processes, alive_before, alive_after):
    """The apparatus's own storage traffic in a unit's window (X-1272): the rise of the runner's /proc/self/io, which
    holds, as their parent, every process it reaped in the window, each with its whole life, since none was alive when
    the window opened and all were reaped when it closed. Its written bytes are those it dirtied less those it
    cancelled. `processes` are each reaped process's own counters, read before it was reaped ([{"process", ...}]),
    which the runner's rise must hold. {"why": ...} when it is unknown, never zero: the runner's children could not be
    listed, one was alive when the window opened (its earlier life would count as new) or when it closed (its traffic
    would not be counted yet), a counter is missing, malformed or went backwards, a process's own counters could not be
    read before it was reaped, or the processes' counters add up to more than the runner's rise."""
    out = {"processes": processes}
    if alive_before is None or alive_after is None:
        return dict(out, why="the runner's children could not be listed")
    if alive_before or alive_after:
        return dict(out, why=f"the runner's children {alive_before or alive_after} were alive when the window "
                             f"{'opened' if alive_before else 'closed'}")
    rises = {k: rise((before or {}).get(k), (after or {}).get(k)) for k in IO_FIELDS}
    if any(v is None for v in rises.values()):
        return dict(out, why=f"the runner's /proc/self/io could not be read, or went backwards: {before} then {after}")
    lost = [p.get("process") for p in processes if not all(number(p.get(k), integer=True) for k in IO_FIELDS)]
    if lost:
        return dict(out, why=f"the storage counters of {', '.join(map(str, lost))} could not be read before it was reaped")
    over = [k for k in IO_FIELDS if sum(p[k] for p in processes) > rises[k]]
    if over:
        return dict(out, why=f"the reaped processes' {', '.join(over)} add up to more than the runner's rise, which holds them")
    written = rises["write_bytes"] - rises["cancelled_write_bytes"]
    if written < 0:
        return dict(out, why=f"the runner cancelled more than it dirtied: {rises}")
    return dict(out, read_bytes=rises["read_bytes"], written_bytes=written, write_bytes=rises["write_bytes"],
                cancelled_write_bytes=rises["cancelled_write_bytes"])


class Window:
    """A unit's storage window (X-1272): opened before its server starts, closed once the unit's writes are on the disk
    (the `sync` and settling after it), so that every process the unit starts lives and is reaped inside it. It reads
    the work disk's counters and the runner's own /proc/self/io at each end, and each process reaped through it (`reap`)
    before it is reaped. `close` gives the unit's storage record: the disk's traffic (`storage_delta`) and the
    apparatus's own (`own_traffic`)."""

    def __init__(self, disk):
        self.disk, self.processes = disk, []
        self.alive = live_children()
        self.wall, self.device, self.own = time.monotonic(), device_counters(disk), proc_io("self")

    def reaped(self, name, pid):
        self.processes.append(dict(proc_io(pid) or {}, process=name))

    def close(self):
        own, device, wall = proc_io("self"), device_counters(self.disk), time.monotonic()
        storage = storage_delta(self.disk, self.device, device, wall - self.wall)
        storage["own"] = own_traffic(self.own, own, self.processes, self.alive, live_children())
        return storage


def attribution(name, storage, writes):
    """Someone else's traffic on the work disk in a unit's window, bytes a second (X-1272): what the disk read and
    wrote beyond the apparatus's own traffic (`own_traffic`) and the writeback tolerance, which is what the file system
    moves for the apparatus without charging any of its processes: a second copy of every byte it was charged for
    writing (btrfs keeps metadata DUP, writes each block twice and charges its writer once; data is written once, so
    this is an upper bound), one super block for each sync SQLite can make for a planned write (none for the floor,
    which has no database), and each commit's blocks for each commit the window can hold (btrfs's own every
    COMMIT_INTERVAL_S begun, and the one its closing `sync` makes). Reads and writes are judged apart, so that the
    tolerance for one cannot hide the other. (figure, detail); the figure is None, with `unattributed` saying
    why, when unknown."""
    if not storage or not storage.get("judged") or not number(storage.get("seconds")) or storage["seconds"] <= 0:
        return None, {"unattributed": (storage or {}).get("why") or "the work disk's counters were not read"}
    own = storage.get("own")
    if not isinstance(own, dict) or own.get("why") or not all(number(own.get(k), integer=True) and own[k] >= 0
                                                              for k in ("read_bytes", "written_bytes")):
        return None, {"unattributed": (own.get("why") if isinstance(own, dict) else None)
                      or "the apparatus's own counters were not read"}
    commits = math.ceil(storage["seconds"] / COMMIT_INTERVAL_S) + 1
    syncs = 0 if name == FLOOR else writes * SYNCS
    tolerance = {"written": (METADATA_COPIES - 1) * own["written_bytes"] + syncs * SUPER_BYTES + commits * COMMIT_WRITTEN,
                 "read": commits * COMMIT_READ}
    foreign = {k: max(0, storage[f"{k}_bytes"] - own[f"{k}_bytes"] - tolerance[k]) for k in ("written", "read")}
    return (round((foreign["written"] + foreign["read"]) / storage["seconds"]),
            {"tolerance_written_bytes": tolerance["written"], "tolerance_read_bytes": tolerance["read"],
             "foreign_written_bytes": foreign["written"], "foreign_read_bytes": foreign["read"]})


def disk_model(name):
    """What a unit's own disk traffic grows with: a service's with its planned writes (its creates, updates and
    deletes commit, and with `synchronous` FULL sync the WAL), the floor's with time alone, since it has no database
    and writes nothing (Codex's fourth review: the floor needs a model of its own)."""
    return "per_second" if name == FLOOR else "per_write"


def disk_amount(name, storage, writes):
    """What a unit's traffic is scaled by under its `disk_model`: its planned writes, or its seconds."""
    return storage["seconds"] if disk_model(name) == "per_second" else writes


def disk_rate(name, storage, writes):
    """A unit's work-disk bytes (read and written) per planned write, or per second for the floor; None when its disk
    was not read or there is nothing to scale by."""
    if not storage or not storage.get("judged") or not number(storage.get("seconds")) or storage["seconds"] <= 0:
        return None
    amount = disk_amount(name, storage, writes)
    return (storage["read_bytes"] + storage["written_bytes"]) / amount if amount > 0 else None


def storage_excess(storage, amount, bytes_per, tolerance=DEVICE_TOLERANCE):
    """A unit's disk traffic, a second, beyond (1 + `tolerance`) times its envelope: `bytes_per` its model's unit
    (`disk_model`) times its `amount` of them. That is another process's or the kernel's for someone else. None when
    the disk was not read or there is no envelope: unknown, never zero."""
    if not storage or not storage.get("judged") or not number(bytes_per) or not storage.get("seconds"):
        return None
    excess = storage["read_bytes"] + storage["written_bytes"] - (1 + tolerance) * bytes_per * amount
    return round(max(0.0, excess) / storage["seconds"])


def disk_envelope(units):
    """{"IMPLEMENTATION PHASE": {"model", "bytes_per", "units"}}: for each implementation and phase of a calibration,
    the largest disk traffic per its model's unit (bytes per planned write, or per second for the floor) over the
    calibration's units whose disk was read. A calibration freezes it (`frozen_envelope`) only when every one of those
    units was attributed and lay within the operational allowance and the tolerance of the smallest of its siblings,
    and a judged run is held to it and never re-estimates it (Codex's fourth review: an envelope learnt from the judged
    run's own units absorbs what it should reject). `units` is [(implementation, phase, storage, writes)]."""
    rates = collections.defaultdict(list)
    for name, key, storage, writes in units:
        r = disk_rate(name, storage, writes)
        if r is not None:
            rates[f"{name} {key}"].append(r)
    return {k: {"model": disk_model(k.split(" ")[0]), "bytes_per": round(max(v), 3), "units": len(v)}
            for k, v in sorted(rates.items())}


def disk_bound(name, storage, writes, db_bytes=0):
    """The operational allowance of a unit's own work-disk traffic (X-1271's analytical bound, a conservative
    allowance rather than a proven worst case: Codex's sixth review), bytes read and written, from no run: WRITE_BOUND
    for each planned write (none for the floor, which has no database), the database copy the unit starts on
    (`db_bytes`, written back at its first sync), the files the unit writes beside it (`output_bytes`: the server's
    records and metrics, the generator's report), and one btrfs commit (COMMIT_BYTES) for each COMMIT_INTERVAL_S begun,
    btrfs's own periodic commit, and for the one the unit's closing `sync` makes. None when the unit's disk or its
    output was not read: unknown, never zero."""
    if not storage or not storage.get("judged") or not number(storage.get("seconds")) or storage["seconds"] <= 0 \
            or not number(storage.get("output_bytes"), integer=True) or storage["output_bytes"] < 0:
        return None
    commits = math.ceil(storage["seconds"] / COMMIT_INTERVAL_S) + 1
    return db_bytes + storage["output_bytes"] + commits * COMMIT_BYTES + (0 if name == FLOOR else writes) * WRITE_BOUND


def bound_excess(storage, bound):
    """A unit's disk traffic, a second, beyond its operational allowance (`disk_bound`): someone else's, or an
    allowance too small, whatever any other unit did. None when either is unknown."""
    if bound is None or not storage or not storage.get("judged") or not number(storage.get("seconds")) or storage["seconds"] <= 0:
        return None
    return round(max(0.0, storage["read_bytes"] + storage["written_bytes"] - bound) / storage["seconds"])


def frozen_envelope(rounds, machine, made_by):
    """The disk envelope a calibration freezes in its record (X-1271): the largest traffic per model unit of each
    implementation and phase (`disk_envelope`), frozen only when every idle window and unit was judged, every idle
    window moved at most QUIET_IO_BPS, every unit's traffic was attributed to the apparatus within the writeback
    tolerance (`attribution`, X-1272), and every unit lay within its operational allowance and within 1 +
    DEVICE_TOLERANCE times the smallest of its siblings (plus QUIET_IO_BPS each). Otherwise `bytes_per` is None and
    `why` says what failed; the figures stay in `observed`, which only a smoke run, judging nothing, may use."""
    observed = disk_envelope([u[:4] for u in disk_units(rounds)])
    why = []
    if not number(machine.get("storage_unjudged"), integer=True) or machine["storage_unjudged"]:
        why.append(f"{machine.get('storage_unjudged')} disk windows or units were not judged")
    for key, what in (("idle_io_bytes_per_s_max", "in an idle window"),
                      ("unit_foreign_io_bytes_per_s_max", "attributed to no process of the apparatus"),
                      ("unit_excess_io_bytes_per_s_max", "beyond the smallest of a unit's siblings"),
                      ("unit_over_bound_io_bytes_per_s_max", "beyond a unit's operational allowance")):
        if not number(machine.get(key)) or machine[key] > QUIET_IO_BPS:
            why.append(f"{machine.get(key)} bytes a second {what}, over {QUIET_IO_BPS}")
    return {"made_by": made_by, "tolerance": DEVICE_TOLERANCE, "bound_bytes_per_write": WRITE_BOUND,
            "frozen": not why, "why": why, "observed": observed, "bytes_per": None if why else observed}


class Counters:
    """What the machine's CPUs did since a start, so that what other processes used in between (interference) is the
    difference: every CPU's busy and iowait time, the work on the server's and the load generator's CPU sets, this
    process's CPU, its waited children's (the load generator) and the server's. Every raw cumulative counter a judged
    figure uses must have risen (`rise`): one that went backwards is invalid. (The unit's storage has a window of its
    own, which also holds the server's start and stop and the writes' sync: `Window`.)"""

    def __init__(self, server_pid, server_cpus=(), load_cpus=()):
        self.pid, self.server_cpus, self.load_cpus = server_pid, list(server_cpus), list(load_cpus)
        self.take()

    def take(self):
        self.wall = time.monotonic()
        self.lines = cpu_lines(read_text("/proc/stat"))
        self.own, self.kids = own_cpu()
        self.server = process_ticks(read_text(f"/proc/{self.pid}/stat"))

    def since(self):
        later = Counters.__new__(Counters)
        later.pid = self.pid
        later.take()
        wall = later.wall - self.wall
        rises, regressed = cpu_rises(self.lines, later.lines)

        def up(name, a, b, scale=1.0):
            r = rise(a, b)
            if r is None and a is not None and b is not None:
                regressed.append(name)
            return None if r is None else r / scale
        iowait = rise(self.lines.get("cpu"), later.lines.get("cpu"), IOWAIT_FIELDS)   # a diagnostic: judges nothing
        out = interference(wall, machine_busy(rises), up("apparatus", self.own, later.own),
                           up("generator", self.kids, later.kids), up("server", self.server, later.server, CLK_TCK),
                           server_work=set_busy(rises, self.server_cpus), load_work=set_busy(rises, self.load_cpus),
                           iowait=None if iowait is None else iowait / CLK_TCK, regressed=regressed)
        return out


def own_cpu():
    """(this process's (user, system) CPU seconds, its waited children's): raw cumulative counters from getrusage.
    Both None where the host has no getrusage (Windows): unknown, never zero (D-2211)."""
    if resource is None:
        return None, None
    own, kids = resource.getrusage(resource.RUSAGE_SELF), resource.getrusage(resource.RUSAGE_CHILDREN)
    return (own.ru_utime, own.ru_stime), (kids.ru_utime, kids.ru_stime)


JUDGED_CPU = ("other_cpus", "other_cpus_server_set", "other_cpus_load_set")


def interference(wall, busy, own, kids, server, server_work=None, load_work=None, iowait=None, regressed=()):
    """What a unit's counters say: the seconds of CPU the load generator and the server used; how many CPUs other
    processes kept busy on average, over every CPU, and on the server's and the load generator's sets (the server
    runs only on its set, the generator and this runner only on theirs; interrupt work there counts as other work);
    and every CPU's iowait. Each argument is a raw counter's rise (`rise`): None when it could not be read or went
    backwards (named in `regressed`), and a negative one is invalid the same way. Each figure made from one is None,
    named in `invalid` when it is one the run judges (JUDGED_CPU): unknown, never zero (Codex's fourth and fifth
    reviews). Separately, the residual (a set's rise less the processes' own) is clamped at zero: /proc/stat's busy time
    is sampled at the kernel's tick and the processes' own is not, so other work from valid rises can come out a little
    below zero; each clamped residual is kept, in seconds, in `clamped_s` (D-1869)."""
    regressed = list(regressed)

    def valid(name, x):
        if x is not None and x < 0:
            regressed.append(name)
            return None
        return x
    busy, own, kids, server = valid("cpu", busy), valid("apparatus", own), valid("generator", kids), valid("server", server)
    server_work, load_work = valid("the server's set", server_work), valid("the generator's set", load_work)
    timed = wall is not None and wall > 0
    clamped = {}

    def residual(name, a, *bs):
        if a is None or any(b is None for b in bs) or not timed:
            return None
        r = a - sum(bs)
        if r < 0:
            clamped[name] = round(r, 3)
        return round(max(0.0, r) / wall, 3)
    r3 = (lambda x: None if x is None else round(x, 3))  # noqa: E731
    out = {"wall_s": r3(wall), "generator_cpu_s": r3(kids), "server_cpu_s": r3(server), "apparatus_cpu_s": r3(own),
           "other_cpus": residual("other_cpus", busy, own, kids, server),
           "other_cpus_server_set": residual("other_cpus_server_set", server_work, server),
           "other_cpus_load_set": residual("other_cpus_load_set", load_work, kids, own),
           "iowait_cpus": round(iowait / wall, 3) if iowait is not None and iowait >= 0 and timed else None}
    out["invalid"] = [k for k in JUDGED_CPU if out[k] is None]
    out["regressed"] = sorted(set(regressed))
    out["clamped_s"] = clamped
    return out


def pending_kb(meminfo):
    """The dirty and writeback memory, in KiB, of /proc/meminfo's text; None when either line is missing or malformed:
    unknown, never zero (Codex's fourth review: a missing line let settling pass)."""
    info = dict(l.split(":", 1) for l in meminfo.splitlines() if ":" in l)
    total = 0
    for k in ("Dirty", "Writeback"):
        parts = (info.get(k) or "").split()
        if len(parts) != 2 or parts[1] != "kB" or not (parts[0].isascii() and parts[0].isdigit()):
            return None
        total += int(parts[0])
    return total


def settle(deadline_s=SETTLE_DEADLINE, window=None):
    """Writes every dirty page back (`sync`, under the deadline, stopped when it passes) and waits, within the same
    deadline, until the dirty and writeback pages are below SETTLED_KB, so that one unit's writes do not land in the
    next one's measurement, and, at the end of a unit's storage `window` (which reaps `sync` through it), are on the
    disk inside its own. When /proc/meminfo's counts cannot be read the machine is not settled, at once."""
    started = time.monotonic()
    p = subprocess.Popen(["sync"], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    synced = reap(p, deadline_s, window, "sync") is not None
    if not synced:
        p.kill()
        reap(p, 5, window, "sync")
    while True:
        pending = pending_kb(read_text("/proc/meminfo"))
        settled = synced and pending is not None and pending <= SETTLED_KB
        if settled or pending is None or time.monotonic() - started > deadline_s:
            out = {"waited_s": round(time.monotonic() - started, 3), "pending_kb": pending, "synced": synced,
                   "settled": settled}
            if pending is None:
                out["why"] = "/proc/meminfo's Dirty or Writeback could not be read"
            return out
        time.sleep(0.2)


def free_port():
    """A port no listener holds, from 20000 to 32767, below the range lent to outgoing connections (D-1041)."""
    rnd = random.SystemRandom()
    for _ in range(500):
        port = rnd.randint(20000, 32767)
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port
    raise RuntimeError("no free port from 20000 to 32767")


def sha256_file(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def run(cmd, timeout, env=None, cwd=ROOT):
    return subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env, encoding="utf-8")


def base_env(home):
    """The whole environment a measured process gets: nothing inherited, tracing off."""
    return {"PATH": "/usr/local/bin:/usr/bin:/bin", "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC", "HOME": home,
            "OTEL_SDK_DISABLED": "true"}


def lock_versions(path):
    """{crate: version} of a Cargo.lock."""
    out, name = {}, None
    for line in read_text(path).splitlines():
        if line.startswith("name = "):
            name = line.split('"')[1]
        elif line.startswith("version = ") and name:
            out.setdefault(name, line.split('"')[1])
            name = None
    return out


def shared_crates():
    """The shared crates' versions in the reference's lock and in Fortis's runtime's, and whether they agree."""
    ours = lock_versions(os.path.join(HERE, "Cargo.lock"))
    fortis = lock_versions(os.path.join(ROOT, "compiler", "Cargo.lock"))
    rows = {c: {"reference": ours.get(c), "fortis": fortis.get(c)} for c in SHARED_CRATES}
    return rows, all(r["reference"] and r["reference"] == r["fortis"] for r in rows.values())


# ---- the implementations -------------------------------------------------------------------------------------------

def find_php(given=None):
    """(command, description) or (None, what is missing): the pinned version, with PHP_MODULES (pdo_sqlite, OPcache,
    sysvsem and sysvshm among them), run with no php.ini and PHP_FLAGS."""
    php = given or shutil.which("php")
    if not php:
        return None, "php is not on PATH"
    try:
        probe = run([php, *PHP_FLAGS, "-r", "echo PHP_VERSION, ' ', implode(',', get_loaded_extensions());"], 60)
    except (OSError, subprocess.TimeoutExpired) as e:
        return None, f"{php} does not run: {e}"
    if probe.returncode:
        return None, f"{php} lacks a working PDO SQLite: {(probe.stdout + probe.stderr)[-300:]}"
    version, _, mods = probe.stdout.strip().partition(" ")
    missing = [m for m in PHP_MODULES if m not in mods.split(",")]
    if missing:
        return None, f"{php} lacks {', '.join(missing)}"
    if version != PINS["php"]:
        return None, f"{php} is PHP {version}, not the pinned {PINS['php']}"
    return php, {"php": php, "version": version, "sha256": sha256_file(php), "flags": PHP_FLAGS}


def find_ruby(given=None):
    """(command, description) or (None, what is missing): the pinned Ruby, and server.rb's pinned gems in
    build/bench/ruby-gems, checked, never installed."""
    ruby = given or shutil.which("ruby")
    if not ruby:
        return None, "ruby is not on PATH"
    server = os.path.join(HERE, "ruby", "server.rb")
    env = dict(base_env(WORK), GEM_HOME=RUBY_GEMS, GEM_PATH=RUBY_GEMS)
    try:
        version = run([ruby, "-e", "print RUBY_DESCRIPTION"], 60, env=env).stdout.strip()
        pins = json.loads(run([ruby, server, "--pins"], 60, env=env).stdout or "{}")
        missing = [f"{g}:{v}" for g, v in pins.items()
                   if run([ruby, "-e", f"gem {g!r}, {'= ' + v!r}"], 60, env=env).returncode]
    except (OSError, subprocess.TimeoutExpired, ValueError) as e:
        return None, f"{ruby} does not run: {e}"
    if not version.startswith(PINS["ruby"]):
        return None, f"{ruby} is {version}, not the pinned {PINS['ruby'].strip()}"
    if missing or not pins:
        return None, (f"{version} ({ruby}) lacks the pinned gems {', '.join(missing)} in build/bench/ruby-gems: install "
                      f"them there before the quiet-machine run (`gem install --no-document --install-dir "
                      f"build/bench/ruby-gems {' '.join(missing)}`), never system-wide")
    return ruby, {"ruby": ruby, "version": version, "sha256": sha256_file(ruby), "gems": pins}


def rel(path):
    """A path as the reports write it: relative to the checkout, never a home directory's absolute path."""
    return os.path.relpath(path, ROOT) if path and os.path.isabs(path) else path


def build_env(**extra):
    """The whole environment of every build whose output is measured: declared, nothing inherited. No RUSTFLAGS,
    CARGO_ENCODED_RUSTFLAGS, CFLAGS, CC, LIBSQLITE3_FLAGS, SQLITE_MAX_* or other CARGO_* setting of the caller's reaches
    one build and not another (fortisc's own runtime build then sets RUSTFLAGS and CFLAGS itself, and strips the SQLite
    ones); HOME stays, for Cargo's home."""
    env = {"PATH": BUILD_PATH, "HOME": os.environ.get("HOME") or ROOT, "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8", "TZ": "UTC"}
    env.update(extra)
    return env


def shown_env(env):
    """An environment as a report records it, with the home directory written `~`."""
    home = os.environ.get("HOME") or "\0"
    return {k: (v.replace(home, "~") if isinstance(v, str) else v) for k, v in env.items()}


def artifact_rlibs(lines, crates=LINKED_CRATES):
    """{crate: rlib} of the library builds a `cargo build --message-format=json` reported, for `crates` (what the
    binaries it built link), or (None, why) when one has no build or more than one."""
    found = {c: set() for c in crates}
    for line in lines:
        try:
            m = json.loads(line)
        except ValueError:
            continue
        if not isinstance(m, dict):
            continue
        target = m.get("target") or {}
        if m.get("reason") == "compiler-artifact" and target.get("name") in found and "lib" in (target.get("kind") or []):
            found[target["name"]].update(f for f in m.get("filenames", []) if f.endswith(".rlib"))
    wrong = [f"{c} has {len(v)} builds" for c, v in found.items() if len(v) != 1]
    return (None, "; ".join(wrong)) if wrong else ({c: next(iter(v)) for c, v in found.items()}, None)


def native_dependencies(deps=NATIVE_DEPS, crates=LINKED_CRATES):
    """{crate: rlib} of the native runtime's dependency directory, which `fortisc build` links every service against
    (`-L dependency=` it): exactly one build of each of `crates`, so that the one found is the one the native service
    links; or (None, why)."""
    out, wrong = {}, []
    for crate in crates:
        found = sorted(glob.glob(os.path.join(deps, f"lib{crate}-*.rlib")))
        if len(found) == 1:
            out[crate] = found[0]
        else:
            wrong.append(f"{rel(deps)} holds {len(found)} builds of {crate}, not one")
    return (None, "; ".join(wrong)) if wrong else (out, None)


def reference_argv(rlibs, out):
    """rustc's arguments for the Rust reference: compiled as `fortisc build` compiles a generated program
    (PROGRAM_FLAGS), against `rlibs` ({crate: rlib}), so that it differs from the native service only in its source."""
    deps = sorted({os.path.dirname(p) for p in rlibs.values()})
    return ["rustc", "--crate-name", "crud_reference", "--edition=2021", "--crate-type", "bin",
            os.path.join(HERE, "reference", "src", "main.rs"), *PROGRAM_FLAGS,
            *[a for d in deps for a in ("-L", f"dependency={d}")],
            *[a for c in REFERENCE_CRATES for a in ("--extern", f"{c}={rlibs[c]}")], "-o", out]


def build_tools(directory):
    """Every binary the comparisons run, built into `directory` (which must not exist) before anything is measured,
    under `build_env`: the tools' manifest, with `error` when a build failed. In order:

    1. fortisc and its workspace (`cargo build --release --offline`, as CONTRIBUTING.md builds it): the VM, and the
       builds of the shared crates fortisc links (from Cargo's own report of what it built);
    2. the CRUD apparatus's Rust half: its unit tests (the reference's, the load generator's and the floor's), then
       crud-load and crud-floor;
    3. the native service: `fortisc build`, which builds the native runtime's dependency directory;
    4. the Rust reference, compiled with `fortisc build`'s flags against that directory's builds of the crates it
       shares with the native service (the measured reference, and the native service's SQLite probe);
    5. the same reference source against fortisc's own builds of them: the probe of the VM's SQLite, never measured."""
    os.makedirs(directory)
    env = build_env()
    tools = {"schema": "crud-tools/v1", "dir": rel(directory), "environment": shown_env(env), "steps": [],
             "program_flags": PROGRAM_FLAGS}
    log = os.path.join(directory, "build.log")

    def step(argv, timeout, cwd=ROOT, **extra):
        started = time.monotonic()
        try:
            p = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=build_env(**extra), encoding="utf-8")
            code, out, err = p.returncode, p.stdout, p.stderr
        except subprocess.TimeoutExpired:
            code, out, err = 124, "", f"passed its {timeout} s deadline"
        except OSError as e:
            code, out, err = 127, "", str(e)
        with open(log, "a", encoding="utf-8", newline="") as f:
            f.write(f"$ {' '.join(rel(a) if a.startswith(ROOT) else a for a in argv)}\n{err[-20000:]}\nexit {code}\n")
        tools["steps"].append({"command": [rel(a) if a.startswith(ROOT) else a for a in argv[:4]], "exit": code,
                               "seconds": round(time.monotonic() - started, 1)})
        if code:
            tools["error"] = f"{' '.join(argv[:3])} failed (exit {code}): {err[-1500:]}"
        return code, out

    def binary(path, **more):
        return {"path": rel(path), "sha256": sha256_file(path), **more}

    tools["rustc"] = run(["rustc", "-vV"], 60, env=env).stdout.strip()
    tools["cargo"] = run(["cargo", "--version"], 60, env=env).stdout.strip()
    code, out = step(["cargo", "build", "--release", "--offline", "--message-format=json"], 3600, cwd=os.path.join(ROOT, "compiler"))
    tools["fortisc"] = binary(FORTISC, built=code == 0) if os.path.exists(FORTISC) else {"built": False}
    if code:
        return tools
    vm_rlibs, why = artifact_rlibs(out.splitlines())
    if why:
        tools["error"] = f"fortisc's dependency builds are ambiguous: {why}"
        return tools
    manifest = os.path.join(HERE, "Cargo.toml")
    for verb, extra in (("test", []), ("build", ["-p", "crud-load"])):
        code, _ = step(["cargo", verb, "--release", "--offline", "--manifest-path", manifest, *extra], 3600, CARGO_TARGET_DIR=TARGET)
        if code:
            return tools
    for name in ("crud-load", "crud-floor"):
        exe = os.path.join(directory, name)
        shutil.copy2(os.path.join(TARGET, "release", name), exe)
        tools[name] = binary(exe)
    native = os.path.join(directory, "fortis-native", "crud")
    os.makedirs(os.path.dirname(native))
    code, _ = step([FORTISC, "build", "--format", "json", "--out", native, SERVICE], 3600)
    if code or not os.path.exists(native):
        tools.setdefault("error", "fortisc build wrote no service")
        return tools
    tools["fortis-native"] = binary(native, built="fortisc build")
    native_rlibs, why = native_dependencies()
    if why:
        tools["error"] = f"the native runtime's dependency builds are ambiguous: {why}"
        return tools
    for name, rlibs, what in (("rust", native_rlibs, "the native runtime's dependency builds"),
                              ("vm-probe", vm_rlibs, "fortisc's own dependency builds (probes the VM's SQLite)")):
        exe = os.path.join(directory, name, "crud-reference")
        os.makedirs(os.path.dirname(exe))
        argv = reference_argv(rlibs, exe)
        code, _ = step(argv, 1800)
        if code:
            return tools
        tools[name] = binary(exe, compiled=f"rustc with fortisc build's flags against {what}",
                             links={c: {"rlib": rel(p), "sha256": sha256_file(p)} for c, p in rlibs.items()})
    return tools


MEASURED = ("fortisc", "crud-load", "crud-floor", "fortis-native", "rust", "vm-probe")


def changed_tools(tools):
    """The binaries of a tools' manifest that are missing or no longer what was built."""
    out = []
    for name in MEASURED:
        b = tools.get(name) or {}
        path = os.path.join(ROOT, b.get("path") or "")
        if not b.get("sha256") or not os.path.isfile(path) or sha256_file(path) != b["sha256"]:
            out.append(name)
    return out


def load_tools(path):
    """(tools, None) from a manifest `build` wrote, every binary still the one it built; or (tools or None, why)."""
    try:
        with open(path, encoding="utf-8") as f:
            tools = json.load(f)
    except (OSError, ValueError) as e:
        return None, f"no tools at {path}: {e}"
    if tools.get("error"):
        return tools, f"the tools did not build: {tools['error']}"
    changed = changed_tools(tools)
    return (tools, f"the tools' binaries changed since they were built: {', '.join(changed)}") if changed else (tools, None)


def tools_for(opts, work):
    """The tools `--tools` names, or built now into the invocation's own directory."""
    if opts.get("tools"):
        return load_tools(opts["tools"])
    tools = build_tools(os.path.join(work, "tools"))
    return tools, tools.get("error")


def commands(wanted, opts, tools):
    """{implementation: (argv with {port}, description)} and {implementation: why it does not run}."""
    found, missing = {}, {}
    fortisc = {"fortisc": rel(FORTISC), "sha256": (tools.get("fortisc") or {}).get("sha256")}
    if "fortis-vm" in wanted:
        found["fortis-vm"] = ([FORTISC, "vm", SERVICE], fortisc)
    if "fortis-native" in wanted:
        n = tools["fortis-native"]
        found["fortis-native"] = ([os.path.join(ROOT, n["path"])], dict(fortisc, built="fortisc build", binary_sha256=n["sha256"]))
    if "php" in wanted:
        php, d = find_php(opts.get("php"))
        if php:
            found["php"] = ([php, *PHP_FLAGS, "-S", "127.0.0.1:{port}", os.path.join(HERE, "php", "index.php")], d)
        else:
            missing["php"] = d
    if "ruby" in wanted:
        ruby, d = find_ruby(opts.get("ruby"))
        if ruby:
            found["ruby"] = ([ruby, os.path.join(HERE, "ruby", "server.rb")], d)
        else:
            missing["ruby"] = d
    if "rust" in wanted:
        r = tools["rust"]
        found["rust"] = ([os.path.join(ROOT, r["path"])], {"sha256": r["sha256"], "compiled": r["compiled"], "links": r["links"]})
    return found, missing


def after_stop(name, argv):
    """What runs once a server has stopped, with its environment: PHP's development server keeps nothing itself, so
    metrics.php writes the registry its requests shared, with the server's own PHP and flags."""
    return [argv[0], *PHP_FLAGS, os.path.join(HERE, "php", "metrics.php")] if name == "php" else None


REGISTRY_SCHEMA = "crud-php-registry/v1"
REGISTRY_ITERATIONS = 2000


def registry_spec():
    """What registry_cost.php needs to fill a registry with every series a finished unit has and to time requests in
    the mix's proportions: each kind's method, route, status and database operations, and its share of a cycle of
    twenty requests."""
    weights = parse_mix()
    return [{"kind": k, "method": ANSWERS[k][0], "route": ANSWERS[k][1], "status": ANSWERS[k][2],
             "operations": [list(op) for op in OPERATIONS[k]], "share": weights[k] // 5} for k in KINDS]


def registry_result(code, out, err, iterations):
    """registry_cost.php's report, read strictly: its schema, every iteration timed, a positive median for a
    request's two updates (`pair_ns`), nothing on its standard error; otherwise {'error': ...}."""
    try:
        r = json.loads(out)
    except ValueError:
        return {"error": f"registry_cost.php exited {code} without a report: {(out + err)[-300:]}"}
    pair = r.get("pair_ns") if isinstance(r, dict) else None
    if code or err.strip() or not isinstance(r, dict) or r.get("schema") != REGISTRY_SCHEMA or r.get("iterations") != iterations \
            or not isinstance(pair, dict) or not all(number(pair.get(k)) and pair[k] > 0 for k in ("p50", "min", "max")):
        return {"error": f"registry_cost.php exited {code} with {json.dumps(r)[:300]} {err[-300:]!r}"}
    return r


def registry_cost(php, work, cpus, smoke=False):
    """What PHP's shared registry costs a request, measured on this PHP with PHP_FLAGS, on the server's CPUs, outside
    any timed phase (php/registry_cost.php): the median time of a request's two registry updates (`started`'s and
    `finished`'s, each one locked read and write of the whole registry) on a registry that already holds every series
    a finished unit has. A diagnostic, published (X-1270): PHP is judged end to end with its registry, and this median
    is taken from PHP's latency figures only in the adjusted reading, which can withhold a verdict and never make one
    (D-1866; the fifth reviews: this said each figure was judged less it, as before X-1270). A dict with `pair_ns`, or
    `error`."""
    iterations = 200 if smoke else REGISTRY_ITERATIONS
    directory = os.path.join(work, "php-registry")
    os.makedirs(directory)
    env = dict(base_env(os.path.join(WORK, "home")), FORTIS_METRICS_FILE=os.path.join(directory, "registry.prom"))
    argv = [php, *PHP_FLAGS, os.path.join(HERE, "php", "registry_cost.php"), str(iterations), json.dumps(registry_spec())]
    try:
        p = subprocess.run(argv, cwd=ROOT, env=env, capture_output=True, text=True, timeout=300,
                           preexec_fn=(lambda: os.sched_setaffinity(0, cpus)) if cpus else None, encoding="utf-8")
    except (OSError, subprocess.TimeoutExpired) as e:
        return {"error": f"registry_cost.php did not finish: {e}"}
    return registry_result(p.returncode, p.stdout, p.stderr, iterations)


def template(work, bad_rows=()):
    """A database in `work`: the model's table with ITEMS rows (and `bad_rows`), in WAL mode, checkpointed into one
    file."""
    os.makedirs(work, exist_ok=True)
    path = os.path.join(work, "contract.db" if bad_rows else "template.db")
    for suffix in ("", "-wal", "-shm"):
        if os.path.exists(path + suffix):
            os.remove(path + suffix)
    db = sqlite3.connect(path)
    db.execute("PRAGMA journal_mode=WAL")
    db.execute(CREATE_TABLE)
    db.executemany('INSERT INTO "items" ("id", "name", "stock") VALUES (?, ?, ?)',
                   [(i, f"item-{i}", (i * 7919) % 1_000_001) for i in range(1, ITEMS + 1)] + [r[:3] for r in bad_rows])
    db.commit()
    db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    db.close()
    return path


def rows_of(path):
    """(rows, quick_check) of a stopped server's database."""
    db = sqlite3.connect(path)
    try:
        return db.execute('SELECT COUNT(*) FROM "items"').fetchone()[0], db.execute("PRAGMA quick_check").fetchone()[0]
    finally:
        db.close()


class Server:
    """One implementation serving a fresh copy of a database, on a free port, on its CPU set, with an environment of
    its own and its output in files in its own directory (`dir`, which must not exist yet). `after` runs once it has
    stopped (`after_stop`). In a unit, the server and `after` are reaped through the unit's storage `window`, which
    reads each one's storage counters before it is reaped (X-1272)."""

    def __init__(self, name, argv, db_path, cpus, directory, after=None, window=None):
        self.name = name
        self.after = after
        self.window = window
        self.after_exit = None
        self.exited_early = None
        self.dir = directory
        os.makedirs(self.dir)
        self.root = os.path.join(self.dir, "root")
        os.makedirs(self.root)
        self.db = os.path.join(self.root, "crud.db")
        shutil.copyfile(db_path, self.db)
        self.port = free_port()
        self.metrics_path = os.path.join(self.dir, "metrics.prom")
        env = base_env(os.path.join(WORK, "home"))
        env.update({"APP__PORT": str(self.port), "APP__API_KEY": KEY, "APP__DATABASE_PATH": "crud.db",
                    "FORTIS_DEV_ROOT": self.root, "FORTIS_METRICS_FILE": self.metrics_path})
        if name == "ruby":
            env.update({"GEM_HOME": RUBY_GEMS, "GEM_PATH": RUBY_GEMS})
        os.makedirs(env["HOME"], exist_ok=True)
        self.env = env
        self.out_path, self.err_path = os.path.join(self.dir, "stdout.txt"), os.path.join(self.dir, "stderr.txt")
        self.out, self.err = open(self.out_path, "w", encoding="utf-8", newline=""), open(self.err_path, "w", encoding="utf-8", newline="")
        self.argv = [a.replace("{port}", str(self.port)) for a in argv]
        self.started = time.monotonic()
        self.proc = subprocess.Popen(self.argv, cwd=ROOT, env=env, stdout=self.out, stderr=self.err,
                                     preexec_fn=(lambda: os.sched_setaffinity(0, cpus)) if cpus else None)
        self.code = None

    def wait_answering(self, deadline_s=START_DEADLINE):
        """Seconds from the process's start until it answered GET /items with 200; None if it ended or timed out."""
        deadline = self.started + deadline_s
        while time.monotonic() < deadline:
            if exited(self.proc):
                return None
            try:
                c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
                c.request("GET", "/items", headers={"X-Api-Key": KEY, "Connection": "close"})
                r = c.getresponse()
                r.read()
                c.close()
                if r.status == 200:
                    return time.monotonic() - self.started
            except OSError:
                pass
            time.sleep(0.005)
        return None

    def stop(self, seconds=60):
        """SIGTERM, then at most `seconds` for the server to exit; its exit status. `exited_early` says whether it had
        already exited, which a stopped server never has. The server, and `after`, are reaped through the window."""
        self.exited_early = exited(self.proc)
        if not self.exited_early:
            self.proc.send_signal(signal.SIGTERM)
        self.code = reap(self.proc, seconds, self.window, self.name)
        if self.code is None:
            self.proc.kill()
            killed = reap(self.proc, 60, self.window, self.name)
            self.code = "killed after SIGTERM" if killed is not None else "still running after SIGKILL"
        for f in (self.out, self.err):
            f.close()
        if self.after:
            self.after_exit = self.run_after()
        return self.code

    def run_after(self, seconds=60):
        """`after`, under its deadline, its output in the server's directory: its exit status, or why it has none."""
        try:
            with open(os.path.join(self.dir, "after-stdout.txt"), "w", encoding="utf-8", newline="") as out, \
                    open(os.path.join(self.dir, "after-stderr.txt"), "w", encoding="utf-8", newline="") as err:
                p = subprocess.Popen(self.after, cwd=ROOT, env=self.env, stdout=out, stderr=err)
        except OSError as e:
            return str(e)
        name = f"{self.name}'s metrics writer"
        code = reap(p, seconds, self.window, name)
        if code is None:
            p.kill()
            reap(p, 10, self.window, name)
            return f"passed its {seconds} s deadline"
        return code

    def output(self):
        return read_text(self.out_path), read_text(self.err_path)

    def metrics(self):
        return read_text(self.metrics_path, None) if os.path.exists(self.metrics_path) else None

    def tail(self):
        out, err = self.output()
        return (out + err)[-1500:]


def started(name, argv, db_path, cpus, directory, window=None):
    """A server answering requests, or (None, why)."""
    server = Server(name, argv, db_path, cpus, directory, after_stop(name, argv), window)
    took = server.wait_answering()
    if took is None:
        alive = not exited(server.proc)
        server.stop(10)
        return None, f"{name} did not answer within {START_DEADLINE} s (alive: {alive}): {server.tail()}"
    return server, None


def probe(name, argv, db_path, work, tools):
    """The effective settings of a connection `name` opens, through its own binding, as a dict (with `problems`).
    PHP's come from the same development server and flags; the native service's and the reference's from the measured
    reference, which links the native runtime's very builds of rusqlite and SQLite; the VM's from the same reference
    source compiled against fortisc's own builds of them (`build_tools`)."""
    directory = os.path.join(work, f"probe-{name}")
    if name.startswith("fortis") or name == "rust":
        tool = tools["vm-probe" if name == "fortis-vm" else "rust"]
        server = Server(name, [os.path.join(ROOT, tool["path"]), "--probe"], db_path, None, directory)
        exited(server.proc, 120)
        server.stop()
        text = server.output()[0]
        linked = {"probed_by": tool["path"], "libsqlite3_sys": tool["links"]["libsqlite3_sys"]}
    elif name == "php":
        server = Server(name, [a if a != os.path.join(HERE, "php", "index.php") else os.path.join(HERE, "php", "probe.php") for a in argv],
                        db_path, None, directory)
        try:
            if server.wait_answering() is None:
                return {"problems": [f"PHP's probe did not start: {server.tail()}"]}
            c = http.client.HTTPConnection("127.0.0.1", server.port, timeout=30)
            c.request("GET", "/", headers={"Connection": "close"})
            text = c.getresponse().read().decode("utf-8", "replace")
            c.close()
        except OSError as e:
            text = f"probe failed: {e}"
        finally:
            server.stop()
    else:
        server = Server(name, [*argv, "--probe"], db_path, None, directory)
        exited(server.proc, 120)
        server.stop()
        text = server.output()[0]
    try:
        found = json.loads(text.strip().splitlines()[-1])
    except (ValueError, IndexError):
        return {"problems": [f"{name}'s probe gave no settings: {text[-500:]}"]}
    if name.startswith("fortis") or name == "rust":
        found.update(linked)
    problems = [f"{name}: {k} is {found.get(k)!r}, the data kit's is {v!r}" for k, v in SETTINGS.items()
                if str(found.get(k)).lower() != str(v)]
    if name == "php":
        if not found.get("opcache_enabled") or found.get("jit_enabled") or found.get("php_ini_loaded") or found.get("server_workers"):
            problems.append(f"PHP runs with OPcache {found.get('opcache_enabled')}, JIT {found.get('jit_enabled')}, php.ini "
                            f"{found.get('php_ini_loaded')!r} and workers {found.get('server_workers')!r}, not as pinned")
        if (found.get("ini") or {}).get("output_buffering") != "4096":
            problems.append(f"PHP's output buffering is {(found.get('ini') or {}).get('output_buffering')!r}, not 4096")
    if name == "ruby" and found.get("yjit"):
        problems.append("Ruby runs with YJIT on")
    found["problems"] = problems
    return found


def contract_of(name, argv, db_path, cpus, work):
    """`name` against the contract on the contract's database: its problems, and its metrics normalised (less what it
    does when it starts) for the line-for-line comparison with the Fortis service's."""
    server, why = started(name, argv, db_path, cpus, os.path.join(work, f"contract-{name}"))
    if server is None:
        return {"problems": [why], "metrics": None}
    answers, problems = [], []
    try:
        for x in CONTRACT:
            got = exchange(server.port, x["method"], x["path"], x["body"], x["headers"])
            answers.append(got)
            problems += check_answer(x, got)
    except (OSError, http.client.HTTPException) as e:
        problems.append(f"the contract's requests failed: {e}")
    code = server.stop()
    out, err = server.output()
    records, stray = parse_output(name, out, err)
    problems += stray
    if len(answers) == len(CONTRACT):
        problems += check_records(records, CONTRACT, answers)
    if server.exited_early:
        problems.append(f"{name} had exited before it was stopped")
    if code not in SERVER_EXITS:
        problems.append(f"{name} exited {code} after SIGTERM")
    text = server.metrics()
    problems += check_metrics(text, CONTRACT)
    return {"problems": problems, "metrics": metric_values(text, startup_of(name))[1] if text else None,
            "exchanges": len(answers)}


def load_phase(tools, server, phase, seed, cpus, window=None):
    """One phase of the load generator against a running server: its JSON result (with the generator's CPU time),
    or {'error': ...}. Its report and its standard error are files in the server's directory (`load.json`,
    `load-stderr.txt`), and it is reaped through the unit's storage `window` (X-1272)."""
    name, connection, concurrency, warmup, requests = phase
    argv = [os.path.join(ROOT, tools["crud-load"]["path"]), "--port", str(server.port), "--key", KEY, "--seed", str(seed), "--items", str(ITEMS),
            "--connection", connection, "--concurrency", str(concurrency), "--warmup", str(warmup), "--requests",
            str(requests), "--mix", MIX]
    out_path, err_path = os.path.join(server.dir, "load.json"), os.path.join(server.dir, "load-stderr.txt")
    with open(out_path, "w", encoding="utf-8", newline="") as out, open(err_path, "w", encoding="utf-8", newline="") as err:
        p = subprocess.Popen(argv, stdout=out, stderr=err, env=base_env(WORK),
                             preexec_fn=(lambda: os.sched_setaffinity(0, cpus)) if cpus else None)
    code = reap(p, PHASE_DEADLINE, window, "the load generator")
    if code is None:
        p.kill()
        reap(p, 60, window, "the load generator")
        return {"error": f"the {name} phase passed its {PHASE_DEADLINE} s deadline"}
    try:
        result = json.loads(read_text(out_path))
    except ValueError:
        return {"error": f"crud-load exited {code} without a result: {read_text(err_path)[-800:]}"}
    if not isinstance(result, dict):
        return {"error": f"crud-load exited {code} with {str(result)[:300]}"}
    if code:
        result["error"] = f"crud-load exited {code}: {result.get('examples')}"
    return result


def generator_share(res, load_cpus):
    """(the generator's CPU over its measured window as a share of its CPU set, its busiest thread's share of that
    window), from its own report: the same window for both. None for what the report does not give."""
    g = res.get("generator") if isinstance(res.get("generator"), dict) else {}
    window, cpu, thread = g.get("window_s"), g.get("cpu_s"), g.get("busiest_thread_share")
    share = cpu / (window * len(load_cpus)) if number(window) and window > 0 and number(cpu) and load_cpus else None
    return (round(share, 4) if share is not None else None), (thread if number(thread) else None)


def unit(tools, name, argv, tpl, phase, seed, cpus, directory):
    """One implementation's one phase (or the floor's) on a fresh server and copy, after the machine has settled and
    the work disk has stayed idle for IDLE_S; then the checks of what it did against the plan the apparatus replays
    itself (`planned`), outside any timing. The floor keeps no records, metrics or rows: its output must be empty; and
    since its figure is the generator's own work, the generator's shares are recorded for it and judge nothing.
    A machine counter that could not be read fails the unit, as missing evidence does. The unit's storage is read over
    its `Window`, from before its server starts until its writes are on the disk (the `sync` and settling after its
    checks), every process it starts reaped through it, and is attributed (`attribution`, X-1272): traffic that is not
    the apparatus's own, beyond the writeback tolerance and QUIET_IO_BPS, fails the unit, and so does traffic that
    cannot be attributed (unknown, never zero). The result has `error` when anything failed, and then no figure of it
    is used."""
    server_cpus, load_cpus = cpus
    settled = settle()
    disk = disk_of(WORK)
    idle = idle_window(disk)
    window = Window(disk)
    server, why = started(name, argv, tpl, server_cpus, directory, window)
    if server is None:
        return {"error": f"start: {why}", "settle": settled}
    counters = Counters(server.proc.pid, server_cpus, load_cpus)
    res = load_phase(tools, server, phase, seed, load_cpus, window)
    used = counters.since()
    code = server.stop()
    out, err = server.output()
    plan = planned(seed, phase[2], phase[3], phase[4])
    problems = [res["error"]] if res.get("error") else []
    if server.exited_early:
        problems.append(f"the server had exited before it was stopped: {server.tail()[-300:]}")
    if code not in SERVER_EXITS:
        problems.append(f"the server exited {code} after SIGTERM: {server.tail()[-300:]}")
    problems += generator_problems(res, phase, seed, plan)
    if used["invalid"]:
        problems.append(f"the machine's counters could not be read for {', '.join(used['invalid'])}"
                        + (f" ({', '.join(used['regressed'])} went backwards)" if used.get("regressed") else "")
                        + ": unknown, never zero")
    records, stray = parse_output(name, out, err)
    problems += stray
    rows = None
    if name != FLOOR:
        problems += record_problems(records, plan)
        problems += metric_problems(server.metrics(), plan, startup_of(name))
        try:
            rows, check = rows_of(server.db)
        except sqlite3.Error as e:
            rows, check = None, str(e)
        expected_rows = ITEMS + plan["all"]["create"] - plan["all"]["delete"]
        if rows != expected_rows or check != "ok":
            problems.append(f"the database holds {rows} rows ({check}), the plan {expected_rows}")
    share, thread = generator_share(res, load_cpus)
    # against the floor the generator's own work is the figure, so its thread is busy much of each round trip by
    # design: there the shares are recorded, and judge nothing
    if name != FLOOR and (share is None or share > GENERATOR_SHARE or thread is None or thread > GENERATOR_SHARE):
        problems.append(f"the load generator used {share} of its CPUs and its busiest thread {thread} of its measured "
                        f"window: it may have limited the figure")
    # the unit's writes onto the disk inside its own window, then the window's storage, attributed (X-1272)
    synced = settle(window=window)
    storage = window.close()
    # everything the unit wrote beside its database (the server's output and metrics, the generator's report), which
    # its operational allowance counts (`disk_bound`)
    storage["output_bytes"] = unit_output_bytes(server.dir)
    foreign, detail = attribution(name, storage, planned_writes(plan))
    storage.update(detail, foreign_bytes_per_s=foreign)
    if foreign is None:
        problems.append(f"the work disk's traffic could not be attributed: {detail.get('unattributed')}: unknown, never zero")
    elif foreign > QUIET_IO_BPS:
        problems.append(f"the work disk moved {foreign} bytes a second that no process of the apparatus accounts for, "
                        f"beyond the writeback tolerance ({detail['foreign_written_bytes']} bytes written and "
                        f"{detail['foreign_read_bytes']} read), over {QUIET_IO_BPS}: not the apparatus's own disk")
    res["server"] = {"exit": code, "access_records": sum(1 for r in records if r["kind"] == "access"),
                     "rows": rows, "dir": rel(server.dir), "after_stop_exit": server.after_exit}
    res["plan"] = plan
    res["machine"] = dict(used, storage=storage, generator_share=share, generator_thread_share=thread, settle=settled,
                          idle=idle, settle_after=synced)
    if problems:
        res["error"] = "; ".join(str(p) for p in problems)
    return res


def figure_of(res, figure):
    """A unit's figure, or None when it failed or does not give a positive finite one."""
    if not res or res.get("error"):
        return None
    try:
        v = (res["throughput_rps"] if figure == "rps" else res["latency_ns"]["p50"] if figure == "p50"
             else res["by_kind"][figure.split("_")[0]]["p50"])
    except (KeyError, TypeError):
        return None
    return v if number(v) and v > 0 else None


def new_work(label):
    """This invocation's own directory: never reused, never removed."""
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    work = os.path.join(WORK, "runs", f"{stamp}-{label}-{os.getpid()}")
    os.makedirs(work)
    return work


HALF = "-half"   # a phase's key when the calibration runs it with the load generator on half its CPUs


def calibration_units(report):
    """One row per unit of a calibration: its drift (last tenth's median over the first tenth's), the generator's
    share of its CPUs and its busiest thread's of the measured window, its throughput, and other processes' use."""
    out = []
    for i, row in enumerate(report.get("rounds", [])):
        for n, results in row["results"].items():
            for p, v in results.items():
                d = v.get("drift") or {}
                m = v.get("machine") or {}
                out.append({"round": i, "implementation": n, "phase": p, "error": v.get("error"),
                            "drift": round(d["last_tenth_p50"] / d["first_tenth_p50"], 4) if d.get("first_tenth_p50") else None,
                            "generator_share": m.get("generator_share"), "generator_thread_share": m.get("generator_thread_share"),
                            "throughput_rps": v.get("throughput_rps"), "other_cpus": m.get("other_cpus")})
    return out


def calibration_reasons(report):
    """Why a calibration (`calibrate`'s report) does not show the apparatus fit to measure its criterion: it was a
    smoke run or did not complete; it ran fewer than CALIBRATION_ROUNDS rounds; an implementation, the floor or a
    phase has fewer units than rounds; PHP's registry cost was not measured; a unit failed; a unit's last tenth's
    median differs from its first tenth's by more than CALIBRATION_DRIFT (the warm-up was short); the generator's
    busiest thread or the generator as a whole went over GENERATOR_SHARE; for the phase the criterion names, the
    throughput with the generator on half its CPUs is under SENSITIVITY of that on all of them in the same round (the
    generator was a limit); or its storage evidence fails: an idle window over QUIET_IO_BPS, a window or unit whose
    disk or own counters could not be read, a unit's traffic that no process of the apparatus accounts for beyond the
    writeback tolerance (`attribution`, X-1272), a unit over its operational allowance (`disk_bound`) or beyond the
    tolerance of the smallest of its siblings (`storage_judgement`), an implementation and phase without every round's
    traffic, or an envelope that was therefore not frozen (`frozen_envelope`). Empty when it is fit."""
    spec = CRITERIA.get(report.get("criterion"))
    if not report.get("calibration") or spec is None:
        return ["not a calibration of a pre-registered criterion"]
    reasons = []
    if report.get("smoke"):
        reasons.append("a smoke calibration proves the code, not the apparatus")
    if report.get("error"):
        reasons.append(f"the calibration did not complete: {report['error'][:300]}")
    rounds = len(report.get("rounds") or [])
    want = SMOKE_CALIBRATION_ROUNDS if report.get("smoke") else CALIBRATION_ROUNDS
    if rounds < want:
        reasons.append(f"{rounds} calibration rounds, not {want}")
    units = collections.defaultdict(list)
    for u in calibration_units(report):
        units[(u["implementation"], u["phase"])].append(u)
    names = [spec["subject"]] + spec["baselines"]
    keys = [p[0] for p in (spec["smoke"]["phases"] if report.get("smoke") else spec["phases"])]
    floor_keys = [k for k in keys if k == "latency"]
    keys += [spec["sensitivity"] + HALF] if spec.get("sensitivity") else []
    if spec["baselines"] and "php" in spec["baselines"] and not (report.get("php_registry") or {}).get("pair_ns"):
        reasons.append(f"PHP's registry cost was not measured: {(report.get('php_registry') or {}).get('error')}")
    disk = report.get("disk_envelope") if isinstance(report.get("disk_envelope"), dict) else {}
    observed = disk.get("observed") if isinstance(disk.get("observed"), dict) else {}
    if disk.get("frozen") is not True or not observed or disk.get("bytes_per") != observed:
        reasons.append(f"the calibration froze no disk envelope: {disk.get('why')}")
    for n in names + [FLOOR]:
        for k in (floor_keys if n == FLOOR else keys):
            found = units.get((n, k), [])
            if not found:
                reasons.append(f"{n} {k}: no unit")
            elif len(found) < rounds:
                reasons.append(f"{n} {k}: {len(found)} units in {rounds} rounds")
            for u in found:
                if u["error"]:
                    reasons.append(f"{n} {k}: round {u['round']}: {u['error'][:200]}")
                    continue
                if u["drift"] is None or abs(u["drift"] - 1) > CALIBRATION_DRIFT:
                    reasons.append(f"{n} {k}: round {u['round']}: the last tenth's median is {u['drift']} of the first tenth's, "
                                   f"beyond {CALIBRATION_DRIFT:.0%}")
                if n != FLOOR and (u["generator_share"] is None or u["generator_share"] > GENERATOR_SHARE
                                   or u["generator_thread_share"] is None or u["generator_thread_share"] > GENERATOR_SHARE):
                    reasons.append(f"{n} {k}: round {u['round']}: the generator used {u['generator_share']} of its CPUs, its "
                                   f"busiest thread {u['generator_thread_share']} of the window, over {GENERATOR_SHARE}")
            e = observed.get(f"{n} {k}")
            if not (isinstance(e, dict) and number(e.get("bytes_per")) and e.get("units") == len(found) == rounds):
                reasons.append(f"{n} {k}: no disk envelope from every round's unit: {e!r}")
        if spec.get("sensitivity") and n != FLOOR:
            full = {u["round"]: u for u in units.get((n, spec["sensitivity"]), [])}
            for u in units.get((n, spec["sensitivity"] + HALF), []):
                whole = (full.get(u["round"]) or {}).get("throughput_rps")
                if whole and u.get("throughput_rps") is not None and u["throughput_rps"] < SENSITIVITY * whole:
                    reasons.append(f"{n}: round {u['round']}: {u['throughput_rps']:.0f} requests a second with the generator on "
                                   f"half its CPUs, under {SENSITIVITY} of {whole:.0f} on all of them: the generator is a limit")
    m = report.get("machine") if isinstance(report.get("machine"), dict) else {}
    if not number(m.get("idle_io_bytes_per_s_max")) or m["idle_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"the work disk was not shown idle: {m.get('idle_io_bytes_per_s_max')} bytes a second in an idle "
                       f"window, at most {QUIET_IO_BPS}")
    if not number(m.get("storage_unjudged"), integer=True) or m["storage_unjudged"]:
        reasons.append(f"{m.get('storage_unjudged')} of the calibration's disk windows or units could not be judged")
    if not number(m.get("unit_foreign_io_bytes_per_s_max")) or m["unit_foreign_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"a unit's disk moved {m.get('unit_foreign_io_bytes_per_s_max')} bytes a second that no process of "
                       f"the apparatus accounts for, beyond the writeback tolerance, over {QUIET_IO_BPS}: not exclusive")
    if not number(m.get("unit_excess_io_bytes_per_s_max")) or m["unit_excess_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"a unit's disk traffic stands out from the smallest of its calibration siblings' by "
                       f"{m.get('unit_excess_io_bytes_per_s_max')} bytes a second, over {QUIET_IO_BPS}")
    if not number(m.get("unit_over_bound_io_bytes_per_s_max")) or m["unit_over_bound_io_bytes_per_s_max"] > QUIET_IO_BPS:
        reasons.append(f"a unit's disk traffic is over its operational allowance by "
                       f"{m.get('unit_over_bound_io_bytes_per_s_max')} bytes a second, over {QUIET_IO_BPS}")
    return reasons


def disk_units(rounds):
    """[(implementation, phase, storage, planned writes, unit)] of every unit of `rounds` that ran (has a machine
    record)."""
    return [(n, k, v["machine"].get("storage"), planned_writes(v["plan"]), v)
            for row in rounds for n, res in row["results"].items() for k, v in res.items() if v.get("machine")]


def storage_judgement(rounds, idle_after, envelope=None, db_bytes=0):
    """The run's storage figures, and each unit's own written into its machine record: each unit's traffic that no
    process of the apparatus accounts for, beyond the writeback tolerance (`attribution`, X-1272), which judges
    whether the disk was the apparatus's; and, as further checks that can only refuse, its traffic beyond its envelope
    (`storage_excess`) and beyond its operational allowance (`disk_bound`, from no run); the busiest idle window
    (before each unit, and `idle_after` the last); the largest of each; how many windows or units could not be
    judged, which is unknown and blocks admission, never a pass; and the run's own largest traffic per implementation
    and phase (`disk_observed`, judging nothing). In a judged run the envelope is the one a calibration froze
    (`envelope`, its `bytes_per`), never re-estimated from the run's units; a unit whose implementation and phase it
    lacks is not judged. In a calibration (`envelope` None) each unit is judged against the smallest of the
    calibration's other units of its implementation and phase (the fifth reviews: against the largest, two units with
    the same burst passed each other and set the envelope), and against its operational allowance, which no unit
    sets. `db_bytes` is the database copy each unit starts on."""
    units = disk_units(rounds)
    foreigns, excesses, overs, idles, unjudged = [], [], [], [idle_after], 0
    for i, (n, k, storage, writes, v) in enumerate(units):
        if envelope is None:
            rates = [r for j, u in enumerate(units) if j != i and u[:2] == (n, k) for r in [disk_rate(n, u[2], u[3])]
                     if r is not None]
            bytes_per = min(rates) if rates else None
        else:
            frozen = envelope.get(f"{n} {k}")
            bytes_per = frozen.get("bytes_per") if isinstance(frozen, dict) and frozen.get("model") == disk_model(n) else None
        judged = bool(storage and storage.get("judged"))
        foreign, detail = attribution(n, storage, writes)
        excess = storage_excess(storage, disk_amount(n, storage, writes), bytes_per) if judged else None
        bound = disk_bound(n, storage, writes, db_bytes) if judged else None
        over = bound_excess(storage, bound)
        if storage:
            storage.update(detail)
            storage.update({"writes": writes, "model": disk_model(n), "foreign_bytes_per_s": foreign,
                            "envelope_bytes_per": bytes_per,
                            "against": "the smallest sibling" if envelope is None else "the frozen envelope",
                            "excess_bytes_per_s": excess, "bound_bytes": bound, "over_bound_bytes_per_s": over})
        idles.append(v["machine"].get("idle"))
        if foreign is None or excess is None or over is None:
            unjudged += 1
        else:
            foreigns.append(foreign)
            excesses.append(excess)
            overs.append(over)
    rates = [i["bytes_per_s"] for i in idles if i and i.get("judged")]
    unjudged += sum(1 for i in idles if not (i and i.get("judged")))
    return {"idle_io_bytes_per_s_max": max(rates, default=None), "unit_foreign_io_bytes_per_s_max": max(foreigns, default=None),
            "unit_excess_io_bytes_per_s_max": max(excesses, default=None),
            "unit_over_bound_io_bytes_per_s_max": max(overs, default=None), "storage_unjudged": unjudged,
            "disk_observed": disk_envelope([u[:4] for u in units]),
            "disk_bound": {"bytes_per_write": WRITE_BOUND, "bytes_per_commit": COMMIT_BYTES, "database_bytes": db_bytes}}


def valid_envelope(bytes_per):
    """Whether a frozen envelope is whole: each entry a model and a finite, non-negative rate."""
    return isinstance(bytes_per, dict) and bool(bytes_per) and all(
        isinstance(e, dict) and e.get("model") in ("per_write", "per_second") and number(e.get("bytes_per")) and e["bytes_per"] >= 0
        for e in bytes_per.values())


def calibrated_envelope(path, criterion, smoke=False):
    """The disk envelope a calibration froze, for a run of `criterion` (B3 of Codex's fourth review): (bytes_per,
    record), the record naming the calibration and its sha256. bytes_per is None, with the record's `why`, when there
    is none to use: no calibration given; one that cannot be read; another criterion's; for a run that is not a smoke
    run, a smoke calibration, one that is not v1_quiet.py's fit record (its `reasons` empty), or one that froze no
    envelope (`frozen_envelope`); or one without a whole envelope. Then every unit's disk is unjudged, and the step is
    not admissible. A smoke run, which judges nothing, may take a smoke calibration's observed figures unfrozen."""
    if not path:
        return None, {"why": "no calibration was given (--calibration): the work disk cannot be judged"}
    record = {"calibration": rel(os.path.abspath(path))}
    try:
        with open(path, encoding="utf-8") as f:
            doc = json.load(f)
        record["sha256"] = sha256_file(path)
    except (OSError, ValueError) as e:
        return None, dict(record, why=f"the calibration cannot be read: {e}")
    doc = doc if isinstance(doc, dict) else {}
    cal = doc["report"] if isinstance(doc.get("report"), dict) else doc
    disk = cal.get("disk_envelope") if isinstance(cal.get("disk_envelope"), dict) else {}
    bytes_per = disk.get("bytes_per") if not smoke else disk.get("bytes_per") or disk.get("observed")
    why = None
    if not cal.get("calibration") or cal.get("criterion") != criterion:
        why = f"not a calibration of {criterion}"
    elif not smoke and cal.get("smoke"):
        why = "a smoke calibration proves the code, not the disk's envelope"
    elif not smoke and doc.get("reasons") != []:
        why = f"not a fit calibration record of v1_quiet.py --calibrate: {(doc.get('reasons') or ['no reasons recorded'])[:3]}"
    elif not smoke and disk.get("frozen") is not True:
        why = f"the calibration froze no envelope: {disk.get('why')}"[:300]
    elif not valid_envelope(bytes_per):
        why = f"the calibration froze no whole disk envelope: {bytes_per!r}"[:300]
    if why:
        return None, dict(record, why=why)
    return bytes_per, dict(record, bytes_per=bytes_per)


def peak(key, machines):
    """The largest of a figure over the units that ran: None (unknown) when any of them lacks it, never the largest of
    the rest (Codex's fourth review)."""
    values = [m.get(key) for m in machines]
    return max(values) if values and all(number(v) for v in values) else None


def machine_summary(rounds, idle_after, envelope=None, db_bytes=0):
    """A run's machine figures over its units, which admission judges (v1_quiet.py's MACHINE_EVIDENCE): the peaks of
    other processes' CPU over every CPU and on each set (unknown when any unit's is), iowait, the generator's shares
    (against the services), the storage figures (`storage_judgement`), the units whose counters were invalid (missing,
    malformed or gone backwards), the units that started unsettled, and, judging nothing, the largest residual a unit's
    CPU figures clamped at zero, in CPUs (D-1869)."""
    units = [(n, v) for row in rounds for n, res in row["results"].items() for v in res.values()]
    machine = [v["machine"] for _, v in units if v.get("machine")]
    servers = [v["machine"] for n, v in units if v.get("machine") and n != FLOOR]
    clamped = [-c / m["wall_s"] for m in machine for c in (m.get("clamped_s") or {}).values()
               if number(c) and number(m.get("wall_s")) and m["wall_s"] > 0]
    after = (idle_after or {}).get("settle") or {}
    return {"other_cpus_max": peak("other_cpus", machine), "other_cpus_server_set_max": peak("other_cpus_server_set", machine),
            "other_cpus_load_set_max": peak("other_cpus_load_set", machine), "iowait_cpus_max": peak("iowait_cpus", machine),
            "generator_share_max": peak("generator_share", servers),
            "generator_thread_share_max": peak("generator_thread_share", servers),
            **storage_judgement(rounds, idle_after, envelope, db_bytes),
            "invalid_observations": sum(1 for m in machine if m.get("invalid")),
            "unsettled_units": sum(1 for m in machine if not (m.get("settle") or {}).get("settled")) + (0 if after.get("settled") else 1),
            "clamped_cpus_max": round(max(clamped), 3) if clamped else 0.0}


def pinned_to(cpus):
    """Pins this runner to `cpus` (the load generator's set while units run, so that the server's set has only the
    server on it) and gives back the set it had."""
    before = os.sched_getaffinity(0)
    if cpus:
        os.sched_setaffinity(0, cpus)
    return before


def measure(criterion, opts):
    """Runs one criterion end to end; returns its report."""
    spec = CRITERIA[criterion]
    smoke, calibrate = opts.get("smoke", False), opts.get("calibrate", False)
    phases = spec["smoke"]["phases"] if smoke else spec["phases"]
    rounds = ((SMOKE_CALIBRATION_ROUNDS if smoke else CALIBRATION_ROUNDS) if calibrate
              else spec["smoke"]["rounds"] if smoke else spec["rounds"])
    label = "calibration: not judged" if calibrate else ("smoke run: not judged" if smoke else None)
    work = new_work(("calibrate-" if calibrate else "") + criterion)
    report = {"rule": spec["rule"], "criterion": criterion, "smoke": smoke, "calibration": calibrate, "seed": SEED,
              "items": ITEMS, "mix": MIX, "work": rel(work),
              "phases": [dict(zip(("name", "connection", "concurrency", "warmup_per_client", "requests_per_client"), p))
                         for p in phases],
              "rounds_planned": rounds, "environment": base_env("<run>")}
    # the disk envelope a judged run is held to was frozen by a calibration before it, and is never re-estimated here
    envelope = None
    if not calibrate:
        envelope, report["disk_envelope"] = calibrated_envelope(opts.get("calibration"), criterion, smoke)
    tools, why = tools_for(opts, work)
    report["tools"] = {k: (tools or {}).get(k) for k in ("dir", "rustc", "cargo", "environment", "program_flags", *MEASURED)}
    if why:
        report["error"] = why
        return report
    wanted = [spec["subject"]] + spec["baselines"]
    found, missing = commands(wanted, opts, tools)
    crates, same = shared_crates()
    report.update({"implementations": {k: v[1] for k, v in found.items()}, "not_run": missing, "shared_crates": crates})
    if criterion == "nfr10" and not same:
        report["error"] = f"the Rust reference's crates are not Fortis's runtime's: {crates}"
        return report
    server_cpus, load_cpus = cpu_halves()
    report["cpus"] = {"server": server_cpus, "load": load_cpus, "disjoint": not set(server_cpus) & set(load_cpus)}
    # which disk the units' storage is read and attributed on, and what else is on it (X-1272)
    report["work_disk"] = disk_identity(WORK)
    tpl = template(work)
    contract_db = template(work, BAD_ROWS)
    report["template_sha256"] = sha256_file(tpl)
    report["template_bytes"] = os.path.getsize(tpl)
    # the settings and the contract, before anything is timed
    report["settings"] = {n: probe(n, found[n][0], tpl, work, tools) for n in found}
    contracts = {n: contract_of(n, found[n][0], contract_db, server_cpus, work) for n in found}
    reference = contracts.get(spec["subject"], {}).get("metrics")
    report["contract"] = {}
    for name, c in contracts.items():
        diffs = [] if name == spec["subject"] else differences(reference, c["metrics"])
        problems = c["problems"] + report["settings"][name]["problems"]
        report["contract"][name] = {"agrees": not problems and not diffs, "problems": problems[:20],
                                    "differences": diffs[:5], "exchanges": c.get("exchanges", 0)}
    measured = [n for n in found if report["contract"][n]["agrees"]]
    if spec["subject"] not in measured:
        report["error"] = f"the subject {spec['subject']} cannot be measured: {report['contract'].get(spec['subject']) or missing.get(spec['subject'])}"
        return report
    if "php" in measured:
        report["php_registry"] = registry_cost(found["php"][0][0], work, server_cpus, smoke)
        if report["php_registry"].get("error"):
            measured.remove("php")
            missing["php"] = f"its shared registry's cost could not be measured: {report['php_registry']['error']}"
    floor_argv = [os.path.join(ROOT, tools["crud-floor"]["path"])]
    rnd = random.Random(SEED)
    report["rounds"] = []
    before = pinned_to(load_cpus)
    try:
        for r in range(rounds):
            units = [(name, phase, False) for name in measured for phase in phases]
            units += [(FLOOR, phase, False) for phase in phases if phase[0] == "latency"]
            if calibrate and spec.get("sensitivity"):
                units += [(name, phase, True) for name in measured for phase in phases if phase[0] == spec["sensitivity"]]
            rnd.shuffle(units)
            row = {"order": [[n, p[0] + (HALF if h else "")] for n, p, h in units], "results": {n: {} for n in measured + [FLOOR]}}
            for name, phase, half in units:
                key = phase[0] + (HALF if half else "")
                directory = os.path.join(work, f"round-{r:02d}", f"{name}-{key}")
                cpus = (server_cpus, half_set(load_cpus) if half else load_cpus)
                argv = floor_argv if name == FLOOR else found[name][0]
                row["results"][name][key] = unit(tools, name, argv, tpl, phase, SEED + 1000 * r, cpus, directory)
            report["rounds"].append(row)
        settled = settle()
        report["idle_after"] = dict(idle_window(disk_of(WORK)), settle=settled)
    finally:
        os.sched_setaffinity(0, before)
    report["comparisons"] = []
    for baseline in spec["baselines"]:
        entry = {"subject": spec["subject"], "baseline": baseline, "figures": []}
        if baseline not in measured:
            entry.update({"verdict": "not run", "why": missing.get(baseline) or report["contract"].get(baseline)})
            report["comparisons"].append(entry)
            continue
        for phase_name, figure, direction, budget in spec["judged"]:
            series = lambda n: [figure_of(row["results"].get(n, {}).get(phase_name), figure) for row in report["rounds"]]  # noqa: E731
            latency = figure != "rps"
            less = report["php_registry"]["pair_ns"]["p50"] if latency and baseline == "php" else 0.0
            c = compare(series(spec["subject"]), series(baseline), budget, direction, label, rounds,
                        floor=series(FLOOR) if latency else None, less=less)
            entry["figures"].append({"phase": phase_name, "figure": figure, **c})
        entry["verdict"] = combined([f["verdict"] for f in entry["figures"]], label)
        report["comparisons"].append(entry)
    units = [(i, n, p, v) for i, row in enumerate(report["rounds"]) for n, res in row["results"].items() for p, v in res.items()]
    errors = [f"round {i}: {n} {p}: {v['error']}" for i, n, p, v in units if v.get("error")]
    report["machine"] = machine_summary(report["rounds"], report["idle_after"], envelope, report["template_bytes"])
    if calibrate:
        # frozen here, before any judged run, from this calibration's own units, and only when every one of them was
        # attributed (X-1272) and lay within its operational allowance and the tolerance of its smallest sibling, under
        # verified idle windows (X-1271)
        report["disk_envelope"] = frozen_envelope(report["rounds"], report["machine"], f"this calibration's {rounds} rounds")
    changed = changed_tools(tools)
    if changed:
        errors.insert(0, f"the measured binaries changed during the run: {', '.join(changed)}")
    if errors:
        report["error"] = "; ".join(errors[:5])
    not_run = [c for c in report["comparisons"] if c["verdict"] == "not run"]
    if not_run and not report.get("error"):
        report["error"] = "comparisons not run: " + "; ".join(f"{c['baseline']}: {c.get('why') or [f.get('why') for f in c['figures']]}" for c in not_run)[:1500]
    if calibrate:
        report["calibration_units"] = calibration_units(report)
        report["calibration_reasons"] = calibration_reasons(report)
    return report


def start_times(opts):
    """PROG-NFR-06's B half: the VM service's start, from the process's start to its first answered request, on a
    database that exists (its dependencies are available)."""
    runs = 2 if opts.get("smoke") else START_RUNS
    work = new_work("start")
    found, _ = commands(["fortis-vm"], opts, {})
    report = {"rule": "PROG-NFR-06", "application": "the CRUD service as the B API (benchmarks/crud/fortis), on the VM",
              "smoke": bool(opts.get("smoke")), "runs_planned": runs, "budget_s": START_BUDGET_S, "work": rel(work)}
    if not os.path.exists(FORTISC):
        report["error"] = "compiler/target/release/fortisc is not built"
        return report
    tpl = template(work)
    server_cpus, _ = cpu_halves()
    times = []
    for i in range(runs):
        server = Server("fortis-vm", found["fortis-vm"][0], tpl, server_cpus, os.path.join(work, f"start-{i:02d}"))
        took = server.wait_answering()
        server.stop()
        if took is None:
            report["error"] = f"run {i}: no answer within {START_DEADLINE} s: {server.tail()}"
            break
        times.append(took)
    report["seconds"] = [round(t, 4) for t in times]
    if times and len(times) == runs:
        s = sorted(times)
        p95 = s[max(1, -(-95 * len(s) // 100)) - 1]
        report.update({"median_s": round(statistics.median(s), 4), "p95_s": round(p95, 4), "max_s": round(s[-1], 4)})
        report["verdict"] = ("smoke run: not judged" if opts.get("smoke")
                             else "met" if p95 <= START_BUDGET_S else "not met")
    return report


def adjusted_text(a):
    """A figure's adjusted reading, as the report prints it beside the judged end-to-end one."""
    if not a:
        return ""
    less = f" and PHP's registry ({a['baseline_less']} ns)" if a.get("baseline_less") else ""
    shown = (f"{a['ratio']} ({a['ratio_ci95'][0]} to {a['ratio_ci95'][1]})" if "ratio" in a else f"not formed: {a.get('why')}")
    return f"; less the floor (median {a.get('floor_median')} ns){less}: {shown}"


def print_report(report):
    for c in report.get("comparisons", []):
        print(f"{report['rule']}: {c['subject']} against {c['baseline']}: {c['verdict']}" + (f" ({c.get('why')})" if c.get("why") else ""))
        for f in c.get("figures", []):
            adjusted = adjusted_text(f.get("adjusted"))
            if "ratio" in f:
                print(f"  {f['phase']} {f['figure']}: end-to-end ratio {f['ratio']} (95% interval {f['ratio_ci95'][0]} to "
                      f"{f['ratio_ci95'][1]}){adjusted} over {f['rounds']} of {f['rounds_planned']} rounds; budget "
                      f"{f['direction']} {f['budget']}: {f['verdict']}")
            else:
                print(f"  {f['phase']} {f['figure']}: {f['verdict']}: {f.get('why')}{adjusted}")
    if report.get("php_registry"):
        r = report["php_registry"]
        print(f"{report['rule']}: PHP's registry: " + (f"a request's two updates take {r['pair_ns']['p50']} ns (median of {r['iterations']}), "
                                                       f"a diagnostic, taken from PHP's latencies in the adjusted reading only"
                                                       if r.get("pair_ns") else f"not measured: {r.get('error')}"))
    e = report.get("disk_envelope")
    if isinstance(e, dict):
        print(f"{report['rule']}: the disk envelope: " + ((e["made_by"] + (" froze it" if e.get("frozen") else f" froze none: {e.get('why')}"))
                                                          if e.get("made_by") else
                                                          f"{e['calibration']}'s" if e.get("bytes_per") else f"none: {e.get('why')}"))
    if "median_s" in report:
        print(f"{report['rule']}: start median {report['median_s']} s, p95 {report['p95_s']} s, max {report['max_s']} s over "
              f"{len(report['seconds'])} runs; budget p95 at most {START_BUDGET_S} s: {report['verdict']}")
    for name, why in report.get("not_run", {}).items():
        print(f"{report['rule']}: {name} not run: {why}")
    for name, c in report.get("contract", {}).items():
        if not c["agrees"]:
            print(f"{report['rule']}: {name} does not meet the contract: {(c['problems'] + c['differences'])[:3]}")
    m = report.get("machine")
    if m:
        print(f"{report['rule']}: other processes kept at most {m['other_cpus_max']} CPUs busy during a unit "
              f"({m['other_cpus_server_set_max']} on the server's set, {m['other_cpus_load_set_max']} on the generator's); "
              f"the work disk moved at most {m['idle_io_bytes_per_s_max']} bytes a second in an idle window, "
              f"{m.get('unit_foreign_io_bytes_per_s_max')} in a unit that no process of the apparatus accounts for, "
              f"{m['unit_excess_io_bytes_per_s_max']} beyond a unit's envelope and {m.get('unit_over_bound_io_bytes_per_s_max')} "
              f"beyond its operational allowance ({m['storage_unjudged']} not judged); the "
              f"generator used at most {m['generator_share_max']} of its CPUs, its busiest thread "
              f"{m['generator_thread_share_max']} of its measured window; {m['invalid_observations']} units' counters "
              f"could not be read")


def main(argv):
    if not argv or argv[0] not in ("build", "nfr08", "nfr10", "start", "contract", "calibrate"):
        print(__doc__)
        return 2
    opts = {"smoke": "--smoke" in argv}
    for flag in ("--php", "--ruby", "--json", "--tools", "--calibration"):
        if flag in argv:
            opts[flag[2:]] = argv[argv.index(flag) + 1]
    if argv[0] == "build":
        tools = build_tools(os.path.join(new_work("tools"), "tools"))
        if opts.get("json"):
            os.makedirs(os.path.dirname(os.path.abspath(opts["json"])), exist_ok=True)
            with open(opts["json"], "w", encoding="utf-8", newline="") as f:
                json.dump(tools, f, indent=1)
        for step in tools["steps"]:
            print(f"build: {' '.join(step['command'])}: exit {step['exit']} after {step['seconds']} s")
        print(f"build: {'error: ' + tools['error'] if tools.get('error') else 'every binary built'} ({tools['dir']})")
        return 1 if tools.get("error") else 0
    if argv[0] == "contract":
        names = [a for a in argv[1:] if not a.startswith("--") and a not in opts.values()]
        work = new_work("contract")
        tools, why = tools_for(opts, work)
        if why:
            print(json.dumps({"error": why, "work": rel(work)}, indent=1))
            return 1
        found, missing = commands(names, opts, tools)
        tpl = template(work)
        contract_db = template(work, BAD_ROWS)
        server_cpus, _ = cpu_halves()
        results = {n: contract_of(n, found[n][0], contract_db, server_cpus, work) for n in found}
        settings = {n: probe(n, found[n][0], tpl, work, tools) for n in found}
        first = next((r["metrics"] for r in results.values()), None)
        report = {n: {"problems": r["problems"] + settings[n]["problems"], "differences": differences(first, r["metrics"]),
                      "settings": {k: settings[n].get(k) for k in ("sqlite_version", "synchronous", "journal_mode", "wal_autocheckpoint", "cache_size", "page_size", "probed_by")}}
                  for n, r in results.items()}
        report["not_run"] = missing
        report["work"] = rel(work)
        print(json.dumps(report, indent=1))
        return 0 if all(not v["problems"] and not v["differences"] for k, v in report.items() if k not in ("not_run", "work")) else 1
    if argv[0] == "calibrate":
        if len(argv) < 2 or argv[1] not in CRITERIA:
            print(__doc__)
            return 2
        report = measure(argv[1], dict(opts, calibrate=True))
    else:
        report = start_times(opts) if argv[0] == "start" else measure(argv[0], opts)
    if opts.get("json"):
        os.makedirs(os.path.dirname(os.path.abspath(opts["json"])), exist_ok=True)
        with open(opts["json"], "w", encoding="utf-8", newline="") as f:
            json.dump(report, f, indent=1)
    print_report(report)
    for u in report.get("calibration_units", []):
        print(f"calibration: round {u['round']} {u['implementation']} {u['phase']}: last tenth / first tenth median "
              f"{u['drift']}, generator {u['generator_share']} of its CPUs (busiest thread {u['generator_thread_share']}), "
              f"{u['throughput_rps']} requests a second, other processes {u['other_cpus']} CPUs"
              + (f"; error: {u['error'][:300]}" if u["error"] else ""))
    if report.get("calibration"):
        reasons = report.get("calibration_reasons") or []
        print(f"calibration: {'fit to measure' if not reasons else 'not fit: ' + '; '.join(reasons[:8])}")
    if report.get("error"):
        print(f"{report['rule']}: apparatus error: {report['error']}")
        return 1
    return 0


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "conformance", "tools"))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
