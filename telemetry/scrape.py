"""The live view's edges (Platform 6.8; PROG-PRD-67; X-1412, for review): `fortis metrics [DIR]` with no switch reads
the running service's `/metrics` every interval and shows it, in the groups of the package's telemetry definition.
telemetry/live.py computes the figures and the screen; this module finds the service, reads it, and keeps time.

    locate(definition, program, inputs)  where the service listens, as `fortis run` would set it, and the layer that
                                         set the port: interpreter/config.py's `resolve`, one key at a time, so no
                                         other key's value (a secret's least of all) is ever read
    fetch(url, seconds)                  one read of /metrics with a deadline
    judge(answer, url, at, wall)         the reading, or why the answer is not a Fortis service's /metrics
    watch(view, fetch, clock, wall, sleep, emit, rounds)
                                         the refresh loop. Its clock, sleep and fetch are arguments, so
                                         tests/python/telemetry_live runs it on a fake clock and never sleeps
    main(rest, fmt, checked, show, refuse)
                                         the command; a package that serves no /metrics is refused with the
                                         monitoring kit's E-TEL-013 (`refuse`, bin/fortis) before any connection

Every wait has a deadline: a read of /metrics is abandoned after one interval (15 s with --once), and the view says
so; Ctrl+C ends the view and restores the terminal."""
from __future__ import annotations

import http.client
import os
import socket
import ssl
import sys
import urllib.parse
from dataclasses import dataclass, field
from typing import Callable, Dict, List, Optional, Tuple

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
for _p in (ROOT, os.path.join(ROOT, "conformance", "tools")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from telemetry import exposition as X  # noqa: E402
from telemetry import live as L  # noqa: E402

SECOND = L.SECOND
INTERVAL, WINDOW, ONCE_DEADLINE = 2, 10, 15
LIVE_SWITCHES = ("--once", "--all", "--window", "--interval", "--url")
USAGE = ("usage: fortis metrics [DIR] [--once] [--window SECONDS] [--interval SECONDS] [--url URL] [--all] [--format json|text]\n"
         "       fortis metrics --definitions [DIR|FILE.ft] [--format json|text]\n")
UNSET = {"port": "APP__PORT", "address": "APP__ADDRESS"}


# ---- finding the service --------------------------------------------------------------------------------------------

@dataclass
class Place:
    url: Optional[str] = None
    port_from: str = ""
    notes: List[str] = field(default_factory=list)
    problem: Optional[str] = None       # why the view cannot tell where the service listens: --url is the remedy


_INT = {"Int": (-(2 ** 63), 2 ** 63 - 1), "Int64": (-(2 ** 63), 2 ** 63 - 1), "Int32": (-(2 ** 31), 2 ** 31 - 1),
        "Int16": (-(2 ** 15), 2 ** 15 - 1), "Int8": (-128, 127), "UInt": (0, 2 ** 64 - 1), "UInt64": (0, 2 ** 64 - 1),
        "UInt32": (0, 2 ** 32 - 1), "UInt16": (0, 2 ** 16 - 1), "UInt8": (0, 255), "Byte": (0, 255)}


def _bounds(text: str) -> Tuple[Optional[int], Optional[int]]:
    """`<1..65535>`, `<scalars: 1..200>`, `<1..>`: the refinement's bounds."""
    inner = text[text.index("<") + 1:text.rindex(">")] if "<" in text else ""
    inner = inner.split(":", 1)[-1]
    lo, _, hi = inner.partition("..")
    return (int(lo) if lo.strip().lstrip("-").isdigit() else None, int(hi) if hi.strip().lstrip("-").isdigit() else None)


def schema_row(name: str, written: str, initialised: bool) -> Optional[dict]:
    """The loader's row (interpreter/config.py) for a configuration field of type `written`, or None for a type the
    view does not read (a section, a secret, anything but an integer or a string)."""
    optional = written.endswith("?")
    base = written.rstrip("?")
    head = base.split("<", 1)[0]
    row = {"name": name, "optional": optional, "default": initialised, "lo": None, "hi": None}
    if head in _INT:
        lo, hi = _INT[head]
        rlo, rhi = _bounds(base)
        row.update(type="int", lo=max(lo, rlo) if rlo is not None else lo, hi=min(hi, rhi) if rhi is not None else hi)
        return row
    if head == "String":
        row["lo"], row["hi"] = _bounds(base) if "<" in base else (None, None)
        row["type"] = "string"
        return row
    return None


def _part(source: Optional[dict], what: str, fields: Callable[[str], list], inputs: dict) -> Tuple[object, str, str]:
    """(value, layer, how the screen says it) for the service's `port` or `address`; value None when it cannot be told.
    `fields(class)` gives a configuration class's fields: (name, type as written, initialiser's text)."""
    if source is None:
        return None, "", f"the {what} is computed when the service runs"
    if source["from"] == "literal":
        return source["value"], "literal", "written in the source"
    if source["from"] == "default":
        return source["value"], "default", f"the host's default: main passes no {what}:"
    from interpreter import config
    found = next(((t, i) for n, t, i in fields(source["class"]) if n == source["field"]), None)
    row = schema_row(source["field"], found[0], found[1] is not None) if found else None
    if row is None:
        return None, "", f"the {what} comes from {source['class']}.{source['field']}, which the view cannot read"
    got = config.resolve({"fields": [row]}, inputs, [source["field"]])
    setting = source["setting"]
    if "failure" in got:
        f = got["failure"]
        key = f" {f['key']}" if f["key"] else ""
        where = f" in {f['source']}" if f["source"] else ""
        return None, "", f"the configuration does not load: {f['code']}{key}{where}: {f['reason']}"
    if got["source"] == "initialiser":
        if "value" not in source:
            return None, "", f"the {what}'s initialiser is computed when the service runs"
        return source["value"], "initialiser", f"the configuration's initialiser; {setting} is not set here"
    if got["source"] is None:
        return None, "", f"no layer sets {source['class']}.{source['field']} here"
    layer = got["source"]
    how = {"environment": f"{setting} in this view's environment", ".env": f"{setting} in the development root's .env"}.get(
        layer, f"{layer} in the development root")
    return got["value"], layer, how


def locate(definition: dict, fields: Callable[[str], list], inputs: dict) -> Place:
    """Where the service of `definition` listens, as `fortis run` would set it: the source's literal, the host's
    default, or a configuration field read through `Config.load`'s layers (its initialiser; `config/base.yaml`,
    `config/<stage>.yaml` and, in development and test, `.env` in the development root; `APP__` variables in the
    view's own environment). `inputs` are the loader's (interpreter/config.py), without arguments: the view cannot
    see the service's own. `fields(class)` gives a configuration class's fields (`class_fields`)."""
    listens = (definition.get("service") or {}).get("listens") or {}
    port, port_from, port_how = _part(listens.get("port"), "port", fields, inputs)
    if port is None:
        return Place(problem=f"cannot tell the service's port: {port_how}; give its address with --url")
    address, _, address_how = _part(listens.get("address"), "address", fields, inputs)
    if address is None:
        return Place(problem=f"cannot tell the service's address: {address_how}; give its address with --url")
    host = {"0.0.0.0": "127.0.0.1", "::": "::1"}.get(str(address), str(address))
    netloc = f"[{host}]" if ":" in host else host
    notes = [f"port {port}: {port_how}"]
    if (listens.get("address") or {}).get("from") == "configuration":
        notes[0] += f"; address {address}: {address_how}"
    return Place(url=f"http://{netloc}:{port}/metrics", port_from=port_from, notes=notes)


def class_fields(program) -> Callable[[str], list]:
    """`locate`'s `fields` for a loaded program (telemetry/definition.py's `load`)."""
    from telemetry import definition as D

    def fields(qualified: str) -> list:
        module, _, name = qualified.rpartition(".")
        cls = program.declared(module, name) if program is not None else None
        return D.fields_of(cls) if cls is not None and cls.kind == "class" else []
    return fields


def inputs_from(environ: Dict[str, str], cwd: str) -> dict:
    """The loader's inputs as `fortis run` gives them to the service: the view's environment, and the layers' files
    in the development root `FORTIS_DEV_ROOT` names (none without it: `fortis run` then gives the program a fresh,
    empty directory). Only regular files are read, never through a link."""
    files: Dict[str, Optional[str]] = {}
    world = False
    root = environ.get("FORTIS_DEV_ROOT")
    if root:
        root = os.path.join(cwd, root)
        stage = environ.get("FORTIS_STAGE", "development")
        for rel in ("config/base.yaml", f"config/{stage}.yaml", ".env"):
            path = os.path.join(root, *rel.split("/"))
            if os.path.isfile(path) and not os.path.islink(path):
                with open(path, "rb") as f:
                    data = f.read()
                try:
                    files[rel] = data.decode("utf-8")
                except UnicodeDecodeError:
                    files[rel] = None
                if rel == ".env":
                    from interpreter import config
                    world = config.world_readable(path, root)
    return {"environment": dict(environ), "files": files, "dotenv_world_readable": world, "args": []}


def metrics_url(url: str) -> Optional[str]:
    """`--url`'s address with `/metrics` added when it has no path; None for one that is not http or https."""
    parts = urllib.parse.urlsplit(url if "://" in url else "http://" + url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        return None
    path = parts.path if parts.path not in ("", "/") else "/metrics"
    return urllib.parse.urlunsplit((parts.scheme, parts.netloc, path, parts.query, ""))


# ---- reading it -----------------------------------------------------------------------------------------------------

@dataclass
class Answer:
    status: Optional[int] = None
    text: str = ""
    error: Optional[str] = None         # nothing usable came back: why
    late: bool = False                  # the read missed its deadline


def fetch(url: str, seconds: float) -> Answer:
    """One read of `url` within `seconds`, over HTTP, or HTTPS with the certificate verified against the system's
    roots as the Fortis HTTP client verifies it. No proxy: the address is the service's own."""
    parts = urllib.parse.urlsplit(url)
    target = parts.path + (f"?{parts.query}" if parts.query else "")
    if parts.scheme == "https":
        conn = http.client.HTTPSConnection(parts.hostname, parts.port or 443, timeout=seconds, context=ssl.create_default_context())
    else:
        conn = http.client.HTTPConnection(parts.hostname, parts.port or 80, timeout=seconds)
    try:
        conn.request("GET", target, headers={"Accept": "text/plain"})
        response = conn.getresponse()
        body = response.read()
        return Answer(response.status, body.decode("utf-8", "replace"))
    except ConnectionRefusedError:
        return Answer(error="connection refused")
    except (socket.timeout, TimeoutError):
        return Answer(error=f"no answer within {seconds:g} s", late=True)
    except ssl.SSLCertVerificationError as e:
        return Answer(error=f"its certificate is not trusted: {e.verify_message}")
    except (OSError, http.client.HTTPException) as e:
        return Answer(error=(str(e) or type(e).__name__).strip())
    finally:
        conn.close()


def judge(answer: Answer, url: str, at: int, wall: int) -> Tuple[Optional[L.Reading], Optional[str]]:
    """The reading of an answer, or why it is not a Fortis service's `/metrics`."""
    if answer.error is not None:
        return None, f"nothing answers at {url} ({answer.error})"
    if answer.status == 404:
        return None, f"{url} answered 404: another service holds the port, or one built before its head listed operations"
    if answer.status != 200:
        return None, f"{url} answered {answer.status}, not a Fortis service's /metrics"
    try:
        reading = L.reading(answer.text, at, wall)
    except X.ExpositionError as e:
        return None, f"{url} answered text that is not the Prometheus text format ({e})"
    if reading.exposition.family(L.REQUESTS) is None:
        return None, f"{url} answered no http_requests_total: it is not a Fortis service's /metrics"
    return reading, None


# ---- the refresh loop -----------------------------------------------------------------------------------------------

@dataclass
class View:
    url: str
    definition: Optional[dict]
    context: dict                                 # live.snapshot's: port_from, notes, start, all
    interval: int = INTERVAL                      # seconds between reads; with --once --window, the window
    window: Optional[int] = WINDOW                # seconds the "now" figures reach; None for since-start only
    deadline: float = INTERVAL                    # seconds a read may take
    rederive: Optional[Callable[[], Optional[dict]]] = None   # the folder's definition again, None when it does not check
    once: bool = False                            # --once: stop at the first read that finds nothing usable


STALE = "the folder's source does not check; drift is judged against the last source that did"


def watch(view: View, fetch: Callable[[str, float], Answer], clock: Callable[[], int], wall: Callable[[], int],
          sleep: Callable[[int], None], emit: Callable[[dict], None], rounds: Optional[int] = None) -> dict:
    """Read the service every `view.interval` seconds and emit a snapshot each time, `rounds` times (forever when
    None); the last snapshot. A read starts on the interval's ticks, measured from the first, and a tick a slow read
    overran is skipped. A restart (live.restarted, or a refusal between two readings of a service that does not
    serve its start time) drops the older readings and derives the definition again; readings older than the window
    (and half an interval) are dropped. `clock` and `wall` give integer nanoseconds; `sleep` takes them."""
    tick = view.interval * SECOND
    readings: List[L.Reading] = []
    definition, stale, restarted, gap = view.definition, False, False, False
    last: Optional[dict] = None
    good: Optional[dict] = None
    first = clock()
    done = 0
    while True:
        began = clock()
        answer = fetch(view.url, view.deadline)
        at, now_wall = clock(), wall()
        notes = list(view.context.get("notes", []))
        context = dict(view.context, url=view.url, window=view.window, interval=None if view.once else view.interval)
        reading, reason = judge(answer, view.url, at, now_wall)
        if reading is None:
            gap = gap or (bool(readings) and not answer.late)        # a refusal: perhaps a restart
            if answer.late and good is not None:
                last = dict(good, notes=good.get("notes", []) + [f"slow: the last read of /metrics took longer than {view.deadline:g} s"])
            else:
                last = L.down(definition, dict(context, notes=notes + ([STALE] if stale else []), restarted=restarted, stale=stale), now_wall, reason)
        else:
            if readings and (L.restarted(readings[-1], reading) or (gap and L.start_of(reading) is None)):
                readings, restarted = [], True
                if view.rederive is not None:
                    fresh = view.rederive()
                    definition, stale = (fresh, False) if fresh is not None else (definition, True)
            gap = False
            readings.append(reading)
            reach = ((view.window or 0) * SECOND) + tick // 2
            readings = [r for r in readings if reading.at - r.at <= reach]
            if at - began > tick:
                notes.append(f"slow: the last read of /metrics took longer than {view.interval} s")
            if stale:
                notes.append(STALE)
            last = good = L.snapshot(definition, readings, dict(context, notes=notes, restarted=restarted, stale=stale))
        emit(last)
        done += 1
        if (rounds is not None and done >= rounds) or (view.once and not last["up"]):
            return last
        now = clock()
        due = first + done * tick
        while due <= now:
            due += tick
        sleep(due - now)


def outcome(snap: dict) -> int:
    """`--once`'s exit status: 0 for a service that answered with no drift, else 1."""
    d = snap["drift"]
    return 0 if snap["up"] and not d["unlisted"] and not d["missing"] else 1


# ---- the command ----------------------------------------------------------------------------------------------------

def parse(rest: List[str]) -> Tuple[Optional[dict], Optional[str]]:
    """The command's switches and folder, or what is wrong with them."""
    out = {"once": False, "all": False, "window": None, "interval": INTERVAL, "url": None, "folder": None}
    words = []
    i = 0
    while i < len(rest):
        a = rest[i]
        name, eq, value = a.partition("=")
        if name in ("--once", "--all") and not eq:
            out[name[2:]] = True
        elif name in ("--window", "--interval", "--url"):
            if not eq:
                if i + 1 >= len(rest) or rest[i + 1].startswith("--"):
                    return None, f"{name} needs a value"
                value = rest[i + 1]
                i += 1
            if name == "--url":
                out["url"] = value
            elif not value.isdigit() or int(value) < 1:
                return None, f"{name} takes a whole number of seconds, at least 1"
            else:
                out[name[2:]] = int(value)
        elif a.startswith("--"):
            return None, f"{name} is not a switch of this command"
        else:
            words.append(a)
        i += 1
    if len(words) > 1:
        return None, "one package at most"
    out["folder"] = words[0] if words else None
    if out["window"] is not None and not out["once"] and out["window"] < out["interval"]:
        return None, "--window must be at least --interval"
    return out, None


def package_of(path: str) -> Optional[str]:
    here = os.path.abspath(path)
    while not os.path.isfile(os.path.join(here, "project.yaml")):
        parent = os.path.dirname(here)
        if parent == here:
            return None
        here = parent
    return here


class Terminal:
    """The screen redrawn in place on a terminal, in its alternate screen where it has one, restored at the end."""

    def __init__(self, stream, colour: bool, once: bool):
        import datetime
        self.stream, self.colour, self.once = stream, colour, once
        self.zone = datetime.datetime.now().astimezone().tzinfo
        self.alternate = not once and os.name != "nt" and os.environ.get("TERM") not in (None, "", "dumb")
        if self.alternate:
            stream.write("\x1b[?1049h\x1b[?25l")

    def __call__(self, snap: dict) -> None:
        import shutil
        width = shutil.get_terminal_size((100, 40)).columns
        screen = L.render(snap, width, self.colour, self.zone)
        if self.alternate:
            self.stream.write("\x1b[H" + screen.replace("\n", "\x1b[K\n") + "\x1b[J")
        else:
            self.stream.write(screen + ("" if self.once else "\n"))
        self.stream.flush()

    def close(self) -> None:
        if self.alternate:
            self.stream.write("\x1b[?25h\x1b[?1049l")
            self.stream.flush()


def main(rest: List[str], fmt: Optional[str], checked: Callable[[str], Tuple[list, Optional[dict]]],
         show: Callable[[dict, bool], None], refuse: Callable[[str, dict], Optional[dict]]) -> int:
    """`fortis metrics [DIR] [--once] [--window S] [--interval S] [--url URL] [--all]`: 0 after Ctrl+C, or after
    `--once` with a service that answered and no drift; 1 for a package that does not check or serves nothing to
    watch, and for `--once` when nothing usable answers or there is drift; 2 for a wrong invocation or a service
    whose address the view cannot tell."""
    import time
    opts, wrong = parse(rest)
    if wrong:
        sys.stderr.write(f"fortis metrics: {wrong}\n{USAGE}")
        return 2
    as_json = (fmt == "json") if fmt else not sys.stdout.isatty()
    url = metrics_url(opts["url"]) if opts["url"] else None
    if opts["url"] and url is None:
        sys.stderr.write(f"fortis metrics: --url {opts['url']}: give an http or https address\n{USAGE}")
        return 2
    folder = opts["folder"]
    if folder is not None and not os.path.isdir(folder):
        sys.stderr.write(f"fortis metrics: {folder}: no such folder\n{USAGE}")
        return 2
    folder = package_of(folder or os.getcwd())
    if folder is None and url is None:
        where = opts["folder"] or "this folder"
        sys.stderr.write(f"fortis metrics: no package holds {where}: name one, or give the service's address with --url\n{USAGE}")
        return 2
    definition, program, notes = None, None, []
    if folder is not None:
        from telemetry import definition as D
        records, definition = checked(folder)
        if definition is None:
            for r in records:
                show(r, as_json)
            sys.stderr.write(f"{folder}: does not check; nothing watched\n")
            return 1
        program = D.load(folder)
        refused = refuse(opts["folder"] or folder, definition)
        if refused is not None and url is None:
            show(refused, as_json)
            return 1
        if refused is not None:
            notes.append("this folder's package serves no /metrics: drift is not checked")
            definition = None
    context = {"all": opts["all"]}
    if url is not None:
        context.update(port_from="--url")
    else:
        place = locate(definition, class_fields(program), inputs_from(dict(os.environ), os.getcwd()))
        if place.problem:
            sys.stderr.write(f"fortis metrics: {place.problem}\n")
            return 2
        url = place.url
        notes += place.notes
        try:
            rel = os.path.relpath(folder)
        except ValueError:                      # another drive (Windows)
            rel = folder
        context.update(port_from=place.port_from, start="fortis run ." if rel == "." else f"fortis run {rel}")
    context["notes"] = notes
    once = opts["once"]
    window = opts["window"] if once else max(opts["window"] or WINDOW, opts["interval"])
    view = View(url, definition, context, interval=(opts["window"] or opts["interval"]) if once else opts["interval"],
                window=window, deadline=ONCE_DEADLINE if once else opts["interval"], once=once,
                rederive=(lambda: checked(folder)[1]) if folder and definition is not None else None)
    emit = (lambda s: (sys.stdout.write(L.line(s) + "\n"), sys.stdout.flush())) if as_json else None
    terminal = None
    if emit is None:
        import record_colour
        terminal = Terminal(sys.stdout, record_colour.wanted(sys.stdout), once)
        emit = terminal
    rounds = (2 if opts["window"] else 1) if once else None
    try:
        # --once writes one snapshot, the last: with --window, the one with the figures between its two readings
        last = watch(view, fetch, time.monotonic_ns, time.time_ns, lambda ns: time.sleep(ns / SECOND),
                     (lambda s: None) if once else emit, rounds)
        if once:
            emit(last)
        return outcome(last) if once else 0
    except KeyboardInterrupt:
        return 0
    finally:
        if terminal is not None:
            terminal.close()
