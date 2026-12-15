"""The live view's figures and its screen (Platform 6.8; PROG-PRD-67; X-1412, for review): `fortis metrics` with no
switch, which reads a running service's `/metrics` and shows it in the groups of the package's telemetry definition.

Everything here is a pure function of exposition texts and the times they arrived; telemetry/scrape.py holds the
clock, the socket and the terminal. So the same scrapes give the same bytes on every machine, and
tests/cases/telemetry/live.json fixes them:

    reading(text, at_ns, wall_ns)            one scrape, read with telemetry/exposition.py (raises ExpositionError)
    restarted(older, newer)                  whether the process changed between two readings
    snapshot(definition, readings, context)  the `metrics-snapshot` record (reference/schemas/telemetry.schema.json)
    down(definition, context, wall_ns, why)  the record when nothing usable answered
    render(snapshot, width, colour, zone)    the screen, no line wider than `width`: a table's cell is cut in its
                                             middle, prose is broken between words, and the terminal wraps nothing
    line(snapshot)                           the record's JSON line
    once_problems(snapshot, later)           what the truth check asserts of a `--once` snapshot of a served example

The arithmetic is exact: counts are the exposition's integers, sums and bounds its decimals, times integer
nanoseconds, all as fractions; a figure is rounded half to even once, when it is written. A rate is the difference
of two readings over the time measured between them, without extrapolation; a series absent from the older reading
counts as zero there, since a Fortis registry never removes one while the process lives. A quantile is estimated from
the histogram's cumulative buckets as Prometheus's `histogram_quantile` estimates it, so the view and a dashboard
agree on the same window."""
from __future__ import annotations

import datetime
import json
import os
import sys
import textwrap
from dataclasses import dataclass
from fractions import Fraction
from typing import Dict, Iterable, List, Optional, Tuple

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
for _p in (ROOT, os.path.join(ROOT, "conformance", "tools")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from telemetry import exposition as X  # noqa: E402

KIND = "metrics-snapshot"
RULE = "PROG-PRD-67"
REQUESTS, DURATION, IN_FLIGHT, FAILURES = ("http_requests_total", "http_request_duration_seconds", "http_requests_in_flight",
                                           "http_request_failures_total")
DATABASE, OUTGOING, DROPPED = "db_client_operation_duration_seconds", "http_client_request_duration_seconds", "telemetry_spans_dropped_total"
READY, STARTED = "service_ready", "process_start_time_seconds"
# the HTTP client's connections (Platform 4.6.1, 6.6; X-1420)
CONNECTIONS, OPENED = "http_client_open_connections", "http_client_connections_opened_total"
HOST = (REQUESTS, DURATION, IN_FLIGHT, FAILURES, DATABASE, OUTGOING, CONNECTIONS, OPENED, DROPPED, READY, STARTED)
MAIL = "mail_send_duration_seconds"           # the mail kit's sends (Platform 4.7, 6.6; X-1419)
REFUSED = ("rejected", "deferred")            # the outcomes the server chose: refused for good, or for now
OPERATIONAL = ("/health", "/ready", "/metrics")
METHODS = ("GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS", "other")
QUANTILES = (("p50", Fraction(1, 2)), ("p95", Fraction(19, 20)))
SECOND = 10 ** 9
ROWS = 10                      # a long table's rows on the screen, unless --all
ERROR_SHARE = Fraction(1, 20)  # a 5xx share above this is in the error colour
ANSI = {"error": "1;31", "warning": "1;33"}   # record_colour's: the terminal's own colours, which follow its theme


# ---- reading --------------------------------------------------------------------------------------------------------

@dataclass(frozen=True)
class Reading:
    """One scrape: the exposition, when its last byte arrived on the view's monotonic clock, and the wall clock then,
    both in integer nanoseconds."""
    exposition: X.Exposition
    at: int
    wall: int


def reading(text: str, at: int, wall: int) -> Reading:
    return Reading(X.read(text), at, wall)


def _counter(exp: X.Exposition, name: str) -> Dict[Tuple[Tuple[str, str], ...], Fraction]:
    fam = exp.family(name)
    if fam is None:
        return {}
    return {s.labels: Fraction(s.number()) for s in fam.samples if s.name == name}


def _histograms(exp: X.Exposition, name: str) -> Dict[Tuple[Tuple[str, str], ...], X.Histogram]:
    fam = exp.family(name)
    if fam is None or fam.type != "histogram":
        return {}
    return {h.labels: h for h in X.histograms(fam)}


def _gauge(exp: X.Exposition, name: str) -> Optional[Fraction]:
    fam = exp.family(name)
    sample = next((s for s in fam.samples if s.name == name and not s.labels), None) if fam else None
    return Fraction(sample.number()) if sample is not None else None


def _monotonic(exp: X.Exposition) -> Dict[str, Fraction]:
    """Every value that only grows while a process lives: each counter series, and each histogram series' buckets."""
    out: Dict[str, Fraction] = {}
    for fam in exp.families:
        counter = fam.type == "counter" or (fam.type == "untyped" and fam.name.endswith("_total"))
        if counter or fam.type == "histogram":
            for s in fam.samples:
                if counter or s.name.endswith(("_bucket", "_count")):
                    out[s.key()] = Fraction(s.number())
    return out


def start_of(r: Reading) -> Optional[Fraction]:
    """The process's start, from `process_start_time_seconds`; None for a service that does not serve it."""
    return _gauge(r.exposition, STARTED)


def restarted(older: Reading, newer: Reading) -> bool:
    """Whether `newer` comes from another process than `older`: `process_start_time_seconds` changed; or, for a
    service that does not serve it, a counter series fell or went."""
    a, b = _gauge(older.exposition, STARTED), _gauge(newer.exposition, STARTED)
    if a is not None and b is not None:
        return a != b
    old, new = _monotonic(older.exposition), _monotonic(newer.exposition)
    return any(k not in new or new[k] < v for k, v in old.items())


def window_of(readings: List[Reading], measure: bool) -> Optional[Tuple[Reading, Reading]]:
    """The two readings the "now" figures compare: the newest, and the oldest of the same process (the refresh loop
    keeps only the readings its window reaches); None when not `measure`d or there is no such pair."""
    if not measure or len(readings) < 2:
        return None
    newest = readings[-1]
    for r in readings[:-1]:
        if r.at < newest.at and not restarted(r, newest):
            return r, newest
    return None


# ---- arithmetic -----------------------------------------------------------------------------------------------------

def decimal(value: Fraction, places: int) -> str:
    """`value` rounded half to even at `places` decimals, trailing zeros removed: `0.02`, `1`, `0`."""
    n = round(value * 10 ** places)
    sign, n = ("-" if n < 0 else ""), abs(n)
    whole, frac = divmod(n, 10 ** places)
    frac_text = f"{frac:0{places}d}".rstrip("0") if places else ""
    return sign + str(whole) + ("." + frac_text if frac_text else "")


def quantile(q: Fraction, buckets: List[Tuple[Fraction, Fraction]]):
    """The `q` quantile of cumulative `buckets` [(upper bound, count)], the last bound infinite, as Prometheus's
    `histogram_quantile` estimates it: the first bucket whose count reaches q times the total holds it, placed
    linearly between that bucket's lower bound (0 for the first) and its upper bound. None with no observation; in
    the `+Inf` bucket, `(">", the last finite bound)`."""
    total = buckets[-1][1] if buckets else 0
    if total <= 0:
        return None
    rank = q * total
    for i, (bound, count) in enumerate(buckets):
        if count >= rank:
            if bound is None:
                return (">", buckets[-2][0] if len(buckets) > 1 else Fraction(0))
            lower, before = (Fraction(0), Fraction(0)) if i == 0 else buckets[i - 1]
            if i == 0 and bound <= 0:
                return bound
            return lower + (bound - lower) * (rank - before) / (count - before)
    return None


def _bounds(h: X.Histogram) -> List[Tuple[Optional[Fraction], Fraction]]:
    return [(None if b.is_infinite() else Fraction(b), Fraction(c)) for b, c in h.buckets]


def _merge(histograms: Iterable[X.Histogram]) -> List[Tuple[Optional[Fraction], Fraction]]:
    """Several series' cumulative buckets added bound by bound (series of one family share their bounds)."""
    out: Dict[Optional[Fraction], Fraction] = {}
    order: List[Optional[Fraction]] = []
    for h in histograms:
        for b, c in _bounds(h):
            if b not in out:
                out[b] = Fraction(0)
                order.append(b)
            out[b] += c
    return [(b, out[b]) for b in sorted(order, key=lambda b: (b is None, b or 0))]


def _less(new: List[Tuple[Optional[Fraction], Fraction]], old: List[Tuple[Optional[Fraction], Fraction]]):
    """The buckets' growth from `old` to `new`; a bucket absent from `old` counts as zero there."""
    before = dict(old)
    return [(b, c - before.get(b, Fraction(0))) for b, c in new]


def _duration(value) -> Optional[str]:
    if value is None:
        return None
    if isinstance(value, tuple):
        return ">" + decimal(value[1], 6)
    return decimal(value, 6)


def _quantiles(buckets) -> Dict[str, str]:
    out = {}
    for key, q in QUANTILES:
        v = _duration(quantile(q, buckets)) if buckets else None
        if v is not None:
            out[key] = v
    return out


def _rate(delta: Fraction, seconds: Fraction) -> str:
    return decimal(delta / seconds, 3)


def _share(part: Fraction, whole: Fraction) -> str:
    return decimal(part / whole, 3) if whole else "0"


def _iso(wall_ns: int) -> str:
    return datetime.datetime.fromtimestamp(wall_ns // SECOND, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


# ---- the snapshot ---------------------------------------------------------------------------------------------------

def _definition_family(definition: Optional[dict], name: str) -> Optional[dict]:
    if not definition:
        return None
    return next((f for f in definition.get("metrics", []) if f["name"] == name), None)


def _route_order(definition: Optional[dict]) -> List[str]:
    fam = _definition_family(definition, REQUESTS)
    lab = next((lab for lab in fam["labels"] if lab["name"] == "route"), None) if fam else None
    return list(lab.get("values", [])) if lab else []


def _label(labels, name: str) -> str:
    return next((v for k, v in labels if k == name), "")


def _routes(new: X.Exposition, old: Optional[X.Exposition], seconds: Optional[Fraction], order: List[str], all_: bool):
    counts, before = _counter(new, REQUESTS), _counter(old, REQUESTS) if old is not None else {}
    hist = _histograms(new, DURATION)
    hist_before = _histograms(old, DURATION) if old is not None else {}
    keys: Dict[Tuple[str, str], List[Tuple[Tuple[str, str], ...]]] = {}
    for labels in counts:
        method, route = _label(labels, "method"), _label(labels, "route")
        keys.setdefault(("any" if route == "unmatched" else method, route), []).append(labels)
    known = {r: i for i, r in enumerate(order)}
    rank = {m: i for i, m in enumerate(METHODS + ("any",))}
    rows, operations, op_now = [], Fraction(0), Fraction(0)
    for (method, route) in sorted(keys, key=lambda k: (k[1] not in known, known.get(k[1], 0), k[1], rank.get(k[0], len(rank)), k[0])):
        series = keys[(method, route)]
        total = sum(counts[s] for s in series)
        delta = total - sum(before.get(s, Fraction(0)) for s in series)
        if route in OPERATIONAL:
            operations += total
            op_now += delta
            if not all_:
                continue
        if total == 0:
            continue
        errors = sum(counts[s] for s in series if _label(s, "status").startswith("5"))
        errors_before = sum(before.get(s, Fraction(0)) for s in series if _label(s, "status").startswith("5"))
        hkeys = [h for h in hist if _label(h, "route") == route and (method == "any" or _label(h, "method") == method)]
        buckets = _merge(hist[h] for h in hkeys)
        since = {"requests": int(total), "server_errors": int(errors), "server_error_share": _share(errors, total)}
        since.update(_quantiles(buckets))
        row = {"method": method, "route": route, "since_start": since}
        if seconds is not None:
            now = {"per_second": _rate(delta, seconds), "requests": int(delta)}
            if delta:
                now["server_error_share"] = _share(errors - errors_before, delta)
                old_buckets = _merge(hist_before[h] for h in hkeys if h in hist_before)
                now.update(_quantiles(_less(buckets, old_buckets)))
            row["now"] = now
        rows.append(row)
    ops = {"since_start": int(operations)}
    if seconds is not None:
        ops["now"] = {"per_second": _rate(op_now, seconds)}
    return rows, ops


def _failures(new, old, seconds, order, all_):
    counts, before = _counter(new, FAILURES), _counter(old, FAILURES) if old is not None else {}
    known = {r: i for i, r in enumerate(order)}
    rows = []
    for labels, n in counts.items():
        route, code = _label(labels, "route"), _label(labels, "code")
        if (route in OPERATIONAL and not all_) or n == 0:
            continue
        row = {"route": route, "code": code, "since_start": int(n)}
        if seconds is not None:
            row["now"] = {"per_second": _rate(n - before.get(labels, Fraction(0)), seconds)}
        rows.append(row)
    rows.sort(key=lambda r: (-r["since_start"], r["route"] not in known, known.get(r["route"], 0), r["route"], r["code"]))
    return rows


def _timed(new, old, seconds, family: str, keyed) -> List[dict]:
    """The rows of a client histogram, `keyed(labels)` giving each series' row key, the series of a key merged."""
    hist = _histograms(new, family)
    hist_before = _histograms(old, family) if old is not None else {}
    groups: Dict[tuple, List[tuple]] = {}
    for labels in hist:
        groups.setdefault(keyed(labels), []).append(labels)
    out = []
    for key, series in groups.items():
        buckets = _merge(hist[s] for s in series)
        count = buckets[-1][1]
        if count == 0:
            continue
        since = {"count": int(count)}
        since.update(_quantiles(buckets))
        row = {"key": key, "series": series, "since_start": since}
        if seconds is not None:
            grown = _less(buckets, _merge(hist_before[s] for s in series if s in hist_before))
            now = {"per_second": _rate(grown[-1][1], seconds)}
            if grown[-1][1]:
                now.update(_quantiles(grown))
            row["now"] = now
        out.append(row)
    out.sort(key=lambda r: (-r["since_start"]["count"], r["key"]))
    return out


def _database(new, old, seconds):
    rows = []
    for r in _timed(new, old, seconds, DATABASE, lambda labels: (_label(labels, "operation"), _label(labels, "collection"))):
        row = {"operation": r["key"][0], "collection": r["key"][1], "since_start": r["since_start"]}
        if "now" in r:
            row["now"] = r["now"]
        rows.append(row)
    return rows


def _outgoing(new, old, seconds):
    counts = {labels: h.count for labels, h in _histograms(new, OUTGOING).items()}
    counts_before = {labels: h.count for labels, h in _histograms(old, OUTGOING).items()} if old is not None else {}
    opened = {_label(labels, "server_address"): n for labels, n in _counter(new, OPENED).items()}
    rows = []
    for r in _timed(new, old, seconds, OUTGOING, lambda labels: (_label(labels, "server_address"),)):
        failed = [s for s in r["series"] if _label(s, "status") == "error" or _label(s, "status").startswith("5")]
        errors = sum(Fraction(counts[s]) for s in failed)
        since = dict(r["since_start"], errors=int(errors), error_share=_share(errors, Fraction(r["since_start"]["count"])))
        if r["key"][0] in opened:
            # connections opened per request: how often a request found no kept connection (X-1420)
            since["connections_per_request"] = _share(opened[r["key"][0]], Fraction(r["since_start"]["count"]))
        row = {"server_address": r["key"][0], "since_start": since}
        if "now" in r:
            grown = sum(Fraction(counts[s]) - Fraction(counts_before.get(s, 0)) for s in failed)
            now = dict(r["now"])
            total_now = sum(Fraction(counts[s]) - Fraction(counts_before.get(s, 0)) for s in r["series"])
            if total_now:
                now["error_share"] = _share(grown, total_now)
            row["now"] = now
        rows.append(row)
    return rows


def _mail(new, old, seconds):
    """The messages sent to each mail server, with the share it refused (`rejected` or `deferred`), and the time a send
    took (X-1419)."""
    counts = {labels: h.count for labels, h in _histograms(new, MAIL).items()}
    counts_before = {labels: h.count for labels, h in _histograms(old, MAIL).items()} if old is not None else {}
    rows = []
    for r in _timed(new, old, seconds, MAIL, lambda labels: (_label(labels, "server_address"),)):
        refused = [s for s in r["series"] if _label(s, "outcome") in REFUSED]
        n = sum(Fraction(counts[s]) for s in refused)
        since = dict(r["since_start"], refused=int(n), refused_share=_share(n, Fraction(r["since_start"]["count"])))
        row = {"server_address": r["key"][0], "since_start": since}
        if "now" in r:
            now = dict(r["now"])
            total = sum(Fraction(counts[s]) - Fraction(counts_before.get(s, 0)) for s in r["series"])
            if total:
                now["refused_share"] = _share(sum(Fraction(counts[s]) - Fraction(counts_before.get(s, 0)) for s in refused), total)
            row["now"] = now
        rows.append(row)
    return rows


def _counters(definition, new, old, seconds) -> Tuple[List[dict], List[str]]:
    """The counted events: each series of each counted schema's family, and the schemas with none yet. Without a
    definition, every counter the host does not write."""
    if definition:
        families = [(f["name"], f["schema"]) for f in definition.get("metrics", []) if f.get("schema")]
    else:
        families = [(f.name, None) for f in new.families if f.type == "counter" and f.name not in HOST]
    rows, empty = [], []
    for name, schema in families:
        counts = _counter(new, name)
        before = _counter(old, name) if old is not None else {}
        if not counts:
            empty.append(schema or name)
        for labels, n in counts.items():
            row = {"schema": schema, "family": name, "labels": dict(labels), "since_start": int(n)}
            if seconds is not None:
                row["now"] = {"per_second": _rate(n - before.get(labels, Fraction(0)), seconds)}
            rows.append(row)
    return rows, empty


def snapshot(definition: Optional[dict], readings: List[Reading], context: dict) -> dict:
    """The `metrics-snapshot` record of the newest of `readings` (all from the service at `context["url"]`, oldest
    first), with "now" figures over the window `context["window"]` seconds asks for when two readings of one process
    span it. `context`: `url`, `port_from`, `window` (seconds, or None for since-start figures only), `interval`
    (the refresh period, or None), `all` (operational routes among the routes), `restarted` (the view saw the
    process change), `notes` (lines for the screen's header), `stale` (the definition is the last source that
    checked), `start` (how to start the service: `start_command`)."""
    newest = readings[-1]
    pair = window_of(readings, context.get("window") is not None)
    old = pair[0].exposition if pair else None
    seconds = Fraction(pair[1].at - pair[0].at, SECOND) if pair else None
    new = newest.exposition
    order = _route_order(definition)
    all_ = bool(context.get("all"))
    out = _head(definition, context, newest.wall)
    out["up"] = True
    ready = _gauge(new, READY)
    out["ready"] = None if ready is None else ready == 1
    started = _gauge(new, STARTED)
    if started is not None:
        out["started"] = _iso(int(started * SECOND))
    out["restarted"] = bool(context.get("restarted")) or any(restarted(r, newest) for r in readings[:-1])
    out["window"] = {"seconds": decimal(seconds, 3), "scrapes": len(readings) - readings.index(pair[0])} if pair else None
    out["routes"], out["operations"] = _routes(new, old, seconds, order, all_)
    out["failures"] = _failures(new, old, seconds, order, all_)
    out["database"] = _database(new, old, seconds)
    out["outgoing"] = _outgoing(new, old, seconds)
    out["counters"], out["not_recorded"] = _counters(definition, new, old, seconds)
    dropped = _counter(new, DROPPED)
    out["tracing"] = {"enabled": new.family(DROPPED) is not None}
    if out["tracing"]["enabled"]:
        out["tracing"]["spans_dropped"] = int(sum(dropped.values()))
    out["drift"] = drift(definition, new)
    _groups(out, definition, new)
    if "mail" in out["groups"]:
        out["mail"] = _mail(new, old, seconds)
    return out


def drift(definition: Optional[dict], exposition: X.Exposition) -> dict:
    """The series the definition does not list and the families it marks `always` that the scrape lacks: the truth
    check's own comparison (telemetry/definition.py), so the view and the gate cannot disagree."""
    if not definition:
        return {"checked": False, "unlisted": [], "missing": []}
    from telemetry import definition as D
    return {"checked": True, "unlisted": D.unlisted(definition, exposition), "missing": D.missing(definition, exposition)}


def _groups(out: dict, definition: Optional[dict], new: X.Exposition) -> None:
    """Which groups the screen shows: a group whose families neither the definition nor the scrape has is left out."""
    have = set(new.names())
    listed = {f["name"] for f in definition.get("metrics", [])} if definition else set()
    out["groups"] = [g for g, fam in (("database", DATABASE), ("outgoing", OUTGOING), ("mail", MAIL)) if fam in have or fam in listed]


def _head(definition: Optional[dict], context: dict, wall: int) -> dict:
    out = {"kind": KIND, "rule": RULE}
    pkg = definition.get("package", {}) if definition else {}
    service = definition.get("service") if definition else None
    out["package"] = pkg.get("name")
    if pkg.get("version"):
        out["version"] = pkg["version"]
    out["head"] = service["head"] if service else None
    out["url"] = context["url"]
    out["port_from"] = context.get("port_from", "--url")
    out["at"] = _iso(wall)
    out["interval"] = context.get("interval")
    if context.get("notes"):
        out["notes"] = list(context["notes"])
    if context.get("stale"):
        out["stale"] = True
    if context.get("all"):
        out["all"] = True
    if context.get("start"):
        out["start_command"] = context["start"]
    return out


def down(definition: Optional[dict], context: dict, wall: int, reason: str) -> dict:
    """The record of a refresh at which nothing usable answered: nothing listens, the answer is not a Fortis
    service's `/metrics`, or the scrape missed its deadline. `reason` says which."""
    out = _head(definition, context, wall)
    out.update(up=False, reason=reason, ready=None, restarted=bool(context.get("restarted")), window=None, routes=[],
               operations=None, failures=[], database=[], outgoing=[], counters=[], tracing=None,
               drift={"checked": bool(definition), "unlisted": [], "missing": []})
    return out


def line(snap: dict) -> str:
    """The record's JSON line: keys sorted, compact, as every record of `--format json` (docs/agent/records.md)."""
    return json.dumps(snap, sort_keys=True, ensure_ascii=False, separators=(",", ":"))


# ---- the end-to-end check ------------------------------------------------------------------------------------------

def _ordered(text: str):
    return (Fraction(text[1:]), 1) if text.startswith(">") else (Fraction(text), 0)


def once_problems(snap: dict, later: str, sent: Optional[int] = None) -> List[str]:
    """What the end-to-end run asserts of a `--once` snapshot of a served example (the truth check; PROG-PRD-67): only
    what no machine's speed can change. The since-start requests and server errors of each method and route, the
    failure codes and the counted events equal those of `later`, a scrape taken after the view's (the view's own
    read counts on /metrics, which the routes leave out); `sent`, the requests the exercise sent to other routes,
    is their sum; the service is up and ready and nothing drifts; each route has p50 and p95, p50 at most p95."""
    if not snap.get("up"):
        return [f"the view read nothing: {snap.get('reason')}"]
    problems = []
    if snap.get("ready") is not True:
        problems.append(f"ready is {snap.get('ready')}, not true")
    d = snap["drift"]
    if not d.get("checked") or d["unlisted"] or d["missing"]:
        problems.append(f"drift: {d}")
    exp = X.read(later)
    want: Dict[Tuple[str, str], List[int]] = {}
    for labels, n in _counter(exp, REQUESTS).items():
        route = _label(labels, "route")
        if route in OPERATIONAL or n == 0:
            continue
        row = want.setdefault(("any" if route == "unmatched" else _label(labels, "method"), route), [0, 0])
        row[0] += int(n)
        row[1] += int(n) if _label(labels, "status").startswith("5") else 0
    got = {(r["method"], r["route"]): [r["since_start"]["requests"], r["since_start"]["server_errors"]]
           for r in snap["routes"] if r["route"] not in OPERATIONAL}
    if got != want:
        problems.append(f"requests and server errors by method and route: the view {sorted(got.items())}, the scrape {sorted(want.items())}")
    if sent is not None and sum(v[0] for v in got.values()) != sent:
        problems.append(f"the view counts {sum(v[0] for v in got.values())} requests; the exercise sent {sent}")
    failures = {(_label(k, "route"), _label(k, "code")): int(n) for k, n in _counter(exp, FAILURES).items()
                if _label(k, "route") not in OPERATIONAL and n}
    seen = {(f["route"], f["code"]): f["since_start"] for f in snap["failures"]}
    if seen != failures:
        problems.append(f"failures: the view {sorted(seen.items())}, the scrape {sorted(failures.items())}")
    for family in sorted({c["family"] for c in snap["counters"]}):
        counted = {tuple(sorted(c["labels"].items())): c["since_start"] for c in snap["counters"] if c["family"] == family}
        scraped = {tuple(sorted(k)): int(n) for k, n in _counter(exp, family).items()}
        if counted != scraped:
            problems.append(f"{family}: the view {sorted(counted.items())}, the scrape {sorted(scraped.items())}")
    for r in snap["routes"]:
        a = r["since_start"]
        if "p50" not in a or "p95" not in a:
            problems.append(f"{r['method']} {r['route']}: no p50 or p95")
        elif _ordered(a["p50"]) > _ordered(a["p95"]):
            problems.append(f"{r['method']} {r['route']}: p50 {a['p50']} above p95 {a['p95']}")
    return problems


# ---- the screen -----------------------------------------------------------------------------------------------------

def _count(n: int) -> str:
    return f"{n:,}"


def _per_second(text: Optional[str]) -> str:
    """A rate on the screen: one decimal, `<0.1/s` for one that rounds to zero but is not, `0` for none."""
    if text is None:
        return ""
    v = Fraction(text)
    if v == 0:
        return "0"
    whole, tenth = divmod(round(v * 10), 10)
    return "<0.1/s" if whole == 0 and tenth == 0 else f"{whole:,}.{tenth}/s"


def _percent(text: Optional[str]) -> str:
    if text is None:
        return ""
    shown = decimal(Fraction(text) * 100, 1)
    return shown + "%" if shown in ("0", "100") else shown + ("" if "." in shown else ".0") + "%"


def _seconds(text: Optional[str]) -> str:
    """A duration on the screen, in the largest unit that keeps it at or above 1 (`72 ms`, `1.4 s`), milliseconds
    below that (`0.2 ms`); `> 10 s` for one beyond the last finite bucket."""
    if text is None:
        return ""
    if text.startswith(">"):
        return "> " + _seconds(text[1:])
    v = Fraction(text)
    if v >= 1:
        return decimal(v, 1) + " s"
    ms = v * 1000
    if ms >= 10:
        return decimal(ms, 0) + " ms"
    shown = decimal(ms, 1)
    return ("<0.1" if shown == "0" and ms else shown) + " ms"


def _cut(text: str, width: int) -> str:
    """`text` in at most `width` columns, cut in its middle with `…`."""
    if len(text) <= width:
        return text
    if width <= 1:
        return text[:max(0, width)]
    left = (width - 1) // 2
    right = width - 1 - left
    return text[:left] + "…" + (text[-right:] if right else "")


def _paint(text: str, on: bool, part: str = "error") -> str:
    if not on or not text.strip():
        return text
    body = text.strip(" ")
    start = text.index(body)
    return text[:start] + f"\x1b[{ANSI[part]}m{body}\x1b[0m" + text[start + len(body):]


def _visible(text: str) -> int:
    for code in ANSI.values():
        text = text.replace(f"\x1b[{code}m", "")
    return len(text.replace("\x1b[0m", ""))


def _prose(text: str, width: int, indent: str = "", more: Optional[str] = None) -> List[str]:
    """A sentence or two, wrapped at `width` between words; a word longer than a line is cut in its middle."""
    lines = textwrap.wrap(text, width=max(8, width), initial_indent=indent, subsequent_indent=indent if more is None else more,
                          break_long_words=False, break_on_hyphens=False)
    return [_cut(x, width) for x in lines] or [indent.rstrip()]


class Grid:
    """The columns of every table, as wide as the screen allows: a label, then "now" (a rate, a share, p50, p95),
    then " |" and "since start" (a count, a share, p50, p95). Below 100 columns the since-start quantiles go; below
    72 the since-start columns; below 50 all but the label and the first figure. The label takes what is left, at
    most 30 columns; a wide row (a table without shares or quantiles) adds the share and quantile columns to it.
    Without "now" figures (`--once` without `--window`) the since-start columns take the first place."""
    RATE, SHARE, Q, BAR, COUNT = 7, 7, 9, 2, 12

    def __init__(self, width: int, now: bool = True):
        self.single = not now
        self.first = self.COUNT if self.single else self.RATE
        self.rest = width >= 50
        self.since = now and width >= 72
        self.since_q = now and width >= 100
        used = self.first + (self.SHARE + 2 * self.Q if self.rest else 0)
        used += (self.BAR + self.COUNT + self.SHARE if self.since else 0) + (2 * self.Q if self.since_q else 0)
        self.label = max(8, min(30, width - used))

    def row(self, label: str, now: List[str], since: List[str], wide: bool = False, hot: Tuple[bool, bool] = (False, False),
            colour: bool = False) -> str:
        """`now` is [rate, share, p50, p95] and `since` [count, share, p50, p95]; a wide row uses the rate and count."""
        if self.single:
            now, hot = since, (hot[1], hot[1])
        rest = self.SHARE + 2 * self.Q if self.rest else 0
        span = self.label + (rest if wide else 0)
        cells = [_cut(label, span).ljust(span), _cut(now[0], self.first).rjust(self.first)]
        if self.rest and not wide:
            cells += [_paint(now[1].rjust(self.SHARE), colour and hot[0]), now[2].rjust(self.Q), now[3].rjust(self.Q)]
        if self.since:
            cells += [" |", since[0].rjust(self.COUNT)]
            if not wide:
                cells.append(_paint(since[1].rjust(self.SHARE), colour and hot[1]))
                if self.since_q:
                    cells += [since[2].rjust(self.Q), since[3].rjust(self.Q)]
        return "".join(cells).rstrip()


def _clock(iso: Optional[str], zone) -> str:
    if not iso:
        return ""
    t = datetime.datetime.strptime(iso, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc)
    return t.astimezone(zone or datetime.timezone.utc).strftime("%H:%M:%S")


def _title(s: dict) -> str:
    who = f"{s['package']} {s['version']}" if s.get("version") else s["package"]
    return f"{s['head']} ({who})" if s.get("head") else who


def _titled(left: str, when: str, width: int, colour: bool, hot: Optional[str]) -> List[str]:
    """The first line: what is watched and its state, the newest scrape's time at the right; wrapped when it does not
    fit, the time then left out. `hot` is the part painted in the error colour."""
    if len(left) + 2 + len(when) <= width:
        lines = [left + " " * (width - len(left) - len(when)) + when]
    else:
        lines = _prose(left, width, "", "  ")
    if colour and hot:
        lines = [x.replace(hot, _paint(hot, True), 1) for x in lines]
    return lines


def _hot(text: Optional[str]) -> bool:
    return text is not None and Fraction(text) > ERROR_SHARE


def render(s: dict, width: int, colour: bool = False, zone=None) -> str:
    """The screen for the snapshot `s`, at most `width` columns wide (a table's cell cut in its middle, prose broken
    between words), in the terminal's error and warning colours when `colour`; times in `zone` (UTC when None)."""
    width = max(20, width)
    out: List[str] = []
    when = _clock(s.get("at"), zone)
    base = s["url"][:-len("/metrics")] if s["url"].endswith("/metrics") else s["url"]
    if not s["up"]:
        title = f"{_title(s)}: " if s["package"] else ""
        out += _titled(title + s["reason"], when, width, colour, s["reason"])
        for n in s.get("notes", []):
            out += _prose(n, width, "  ", "    ")
        start = s.get("start_command")
        if start:
            out += _prose(f"Start the service in another terminal, in this folder: {start}", width, "  ", "    ")
            out += _prose(f"or, to restart it on every save: {start.replace('fortis run ', 'fortis run --watch ', 1)}", width, "  ", "    ")
        out += _prose("If it runs elsewhere or on another port, give its address: fortis metrics --url http://HOST:PORT", width, "  ", "    ")
        if s.get("interval"):
            out.append("  Waiting; this view starts when it answers.")
        return _screen(out, width)
    ready = {True: "ready", False: "not ready", None: "ready unknown"}[s["ready"]]
    where = f"{_title(s)} at {base}" if s["package"] else base
    out += _titled(f"{where}: up, {ready}", when, width, colour, "not ready" if s["ready"] is False else None)
    for n in s.get("notes", []):
        out += _prose(n, width, "  ", "    ")
    started = f"since {_clock(s['started'], zone)}, when this process began counting" if s.get("started") else "since the service started"
    if s.get("restarted"):
        started = (f"restarted at {_clock(s['started'], zone)}; " if s.get("started") else "restarted; ") + started
    if s["window"]:
        now = f"now: the last {_seconds(s['window']['seconds'])}" + (f", every {s['interval']} s" if s.get("interval") else "")
    else:
        now = "now: waiting for a second scrape" if s.get("interval") else "now: not measured (--once without --window)"
    out += _prose(f"{now}; since start: {started}", width, "  ", "    ")
    measured = s["window"] is not None
    grid = Grid(width, now=measured or bool(s.get("interval")))
    out += _requests(s, grid, width, colour, measured)
    out += _failures_rows(s, grid)
    out.append("")
    out += _prose({True: "READINESS  ready: every readiness check passes (service_ready 1)",
                   False: "READINESS  not ready: a readiness check fails (service_ready 0)",
                   None: "READINESS  unknown: the service does not serve service_ready"}[s["ready"]], width, "", "           ")
    if colour and s["ready"] is False:
        out[-1] = out[-1].replace("not ready", _paint("not ready", True), 1)
    if "database" in s.get("groups", []):
        out.append("")
        if not s["database"]:
            out.append("DATABASE: no operation yet")
        else:
            out.append(grid.row("DATABASE (sqlite)", ["now", "", "p50", "p95"], ["since start", "", "p50", "p95"]))
            out += _timed_rows(grid, s["database"], lambda r: f"  {r['operation']:<10}{r['collection']}", s.get("all"), "operations")
            if any(r["operation"] == "REACHABLE" for r in s["database"]):
                out += _prose("REACHABLE includes the readiness checks each read of /metrics makes, this view's own included.", width, "  ", "  ")
    if "outgoing" in s.get("groups", []):
        out.append("")
        if not s["outgoing"]:
            out.append("OUTGOING HTTP: no request yet")
        else:
            out.append(grid.row("OUTGOING HTTP", ["now", "err", "p50", "p95"], ["since start", "err", "p50", "p95"]))
            out += _timed_rows(grid, s["outgoing"], lambda r: f"  {r['server_address']}", s.get("all"), "hosts", "error_share")
            opened = [r for r in s["outgoing"][: None if s.get("all") else ROWS] if "connections_per_request" in r["since_start"]]
            if opened:
                shares = ", ".join(f"{r['server_address']} {_percent(r['since_start']['connections_per_request'])}" for r in opened)
                out += _prose(f"New connections per request since start: {shares}.", width, "  ", "  ")
    if "mail" in s.get("groups", []):
        out.append("")
        if not s.get("mail"):
            out.append("OUTGOING MAIL: no message yet")
        else:
            out.append(grid.row("OUTGOING MAIL", ["now", "ref", "p50", "p95"], ["since start", "ref", "p50", "p95"]))
            out += _timed_rows(grid, s["mail"], lambda r: f"  {r['server_address']}", s.get("all"), "mail servers", "refused_share")
            out += _prose("ref: the share of messages the server refused, for good (rejected) or for now (deferred).", width, "  ", "  ")
    out += _counter_rows(s, grid)
    out.append("")
    t = s["tracing"]
    out += _prose(f"TRACING  on: {_count(t['spans_dropped'])} spans dropped since start" if t["enabled"] else
                  "TRACING  off: the service exports no spans (set OTEL_EXPORTER_OTLP_ENDPOINT where it runs)", width, "", "         ")
    out.append("")
    d = s["drift"]
    if not d["checked"]:
        out += _prose("Drift is not checked: there is no package's definition to compare with (--url outside a package).", width)
    elif d["unlisted"] or d["missing"]:
        out += _drift(s, width, colour, base)
    else:
        out += _prose("Every series is in this folder's definition.", width)
    out += _prose("p50 and p95 are estimated from the histogram's buckets, as the dashboard estimates them.", width)
    return _screen(out, width)


def _screen(lines: List[str], width: int) -> str:
    return "\n".join(x if _visible(x) <= width else _cut(x, width) for x in lines) + "\n"


def _requests(s: dict, grid: Grid, width: int, colour: bool, measured: bool) -> List[str]:
    out = ["", grid.row("REQUESTS", ["now", "5xx", "p50", "p95"], ["since start", "5xx", "p50", "p95"])]
    if not s["routes"]:
        out.append("  no request yet")
    for r in s["routes"]:
        n, a = r.get("now", {}), r["since_start"]
        if not measured:
            nows = ["…" if s.get("interval") else "", "", "", ""]
        elif not n.get("requests"):
            nows = ["0", "", "", ""]
        else:
            nows = [_per_second(n["per_second"]), _percent(n.get("server_error_share")), _seconds(n.get("p50")), _seconds(n.get("p95"))]
        since = [_count(a["requests"]), _percent(a["server_error_share"]), _seconds(a.get("p50")), _seconds(a.get("p95"))]
        out.append(grid.row(f"  {r['method']:<6}{r['route']}", nows, since, hot=(_hot(n.get("server_error_share")), _hot(a["server_error_share"])),
                            colour=colour))
    if not any(r["route"] in OPERATIONAL for r in s["routes"]):
        ops = s["operations"]
        rate = _per_second(ops["now"]["per_second"]) + " now, " if measured else ""
        out += _prose(f"/health, /ready and /metrics: {rate}{_count(ops['since_start'])} since start (--all lists them)", width, "  ", "    ")
    return out


def _failures_rows(s: dict, grid: Grid) -> List[str]:
    if not s["failures"]:
        return []
    out = ["", grid.row("FAILURES", ["now", "", "", ""], ["since start", "", "", ""], wide=True)]
    shown = s["failures"] if s.get("all") else s["failures"][:ROWS]
    for f in shown:
        out.append(grid.row(f"  {f['route']:<10} {f['code']}", [_per_second(f["now"]["per_second"]) if "now" in f else "", "", "", ""],
                            [_count(f["since_start"]), "", "", ""], wide=True))
    if len(shown) < len(s["failures"]):
        out.append(f"  {len(s['failures']) - len(shown)} more (--all lists them)")
    return out


def _counter_rows(s: dict, grid: Grid) -> List[str]:
    if not (s["counters"] or s.get("not_recorded")):
        return []
    out = ["", grid.row("COUNTED EVENTS (metrics:)", ["now", "", "", ""], ["since start", "", "", ""], wide=True)]
    last = None
    for c in s["counters"]:
        name = c["schema"] or c["family"]
        pairs = " ".join(f"{k}={v}" for k, v in c["labels"].items())
        label = f"  {name} {pairs}".rstrip() if name != last else f"  {' ' * len(name)} {pairs}"
        last = name
        out.append(grid.row(label, [_per_second(c["now"]["per_second"]) if "now" in c else "", "", "", ""],
                            [_count(c["since_start"]), "", "", ""], wide=True))
    for name in s.get("not_recorded", []):
        out.append(f"  {name}: none recorded yet")
    return out


def _timed_rows(grid: Grid, rows: List[dict], label, all_rows: bool, what: str, share: Optional[str] = None) -> List[str]:
    out = []
    shown = rows if all_rows else rows[:ROWS]
    for r in shown:
        n, a = r.get("now"), r["since_start"]
        if n is None:
            nows = ["", "", "", ""]
        elif n["per_second"] == "0":
            nows = ["0", "", "", ""]
        else:
            nows = [_per_second(n["per_second"]), _percent(n.get(share)) if share else "", _seconds(n.get("p50")), _seconds(n.get("p95"))]
        since = [_count(a["count"]), _percent(a.get(share)) if share else "", _seconds(a.get("p50")), _seconds(a.get("p95"))]
        out.append(grid.row(label(r), nows, since))
    if len(shown) < len(rows):
        out.append(f"  {len(rows) - len(shown)} more {what} (--all lists them)")
    return out


def _series(keys: List[str]) -> List[str]:
    """Drift's series as the screen lists them: a histogram series once, its buckets, sum and count as one line."""
    import re
    out, seen = [], set()
    for k in keys:
        name, brace, rest = k.partition("{")
        base = re.sub(r"_(bucket|sum|count)$", "", name)
        if base == name:
            out.append(k)
            continue
        labels = re.sub(r'(^|,)le="(?:[^"\\]|\\.)*"', "", rest[:-1] if brace else "").strip(",")
        if (base, labels) in seen:
            continue
        seen.add((base, labels))
        out.append(f"{base}_bucket{{{labels}{', ' if labels else ''}…}}")
    return out


def _drift(s: dict, width: int, colour: bool, base: str) -> List[str]:
    d = s["drift"]
    out = []
    if d["unlisted"]:
        series = _series(d["unlisted"])
        n = len(series)
        shown = series if s.get("all") else series[:ROWS]
        out.append(_paint(_cut(f"NOT IN THIS FOLDER'S DEFINITION ({n} series)", width), colour, "warning"))
        out += ["  " + _cut(k, width - 2) for k in shown]
        if len(shown) < n:
            out.append(f"  {n - len(shown)} more (--all lists them)")
    if d["missing"]:
        n = len(d["missing"])
        out.append(_paint(_cut(f"IN THIS FOLDER'S DEFINITION BUT NOT SERVED ({n} {'family' if n == 1 else 'families'})", width), colour, "warning"))
        out += ["  " + _cut(k, width - 2) for k in d["missing"]]
    out += _prose(f"The service at {base} runs other source than this folder holds: restart it (fortis run --watch restarts "
                  "it on each save), or point --url at the service this folder is. If it does run this source, the "
                  "definition is wrong: please report it.", width, "  ", "  ")
    return out
