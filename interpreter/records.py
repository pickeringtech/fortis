"""Runtime records (PROG-DIA-07): every runtime failure report, observation frame, observation event and
test result exists as a schema-valid record; the human text is rendered from it. `SCHEMAS` is the single
definition; `validate` checks a record structurally (required keys, value types) before it is emitted."""
from __future__ import annotations

import json
import os
import stat
from typing import Any, Dict, List, Optional, Tuple


def shown_path(file: str, package_dir: Optional[str] = None) -> str:
    """How a runtime record names a module's file, as fortisc's `shown_path` does for the VM and native code (D-302):
    a module of a package relative to the package's directory, and a standalone module relative to the current
    directory when it lies below it (the corpus runs from the repository root), else by its file name. Never
    absolute, because a native executable carries it; written with `/` on every host, as every record's file is
    (D-2200). A module on another drive than its package's directory (Windows) has no relative path: it is named
    absolute, as fortisc's component walk then names it."""
    f = real_path(file)
    if package_dir is not None:
        try:
            return os.path.relpath(f, real_path(package_dir)).replace(os.sep, "/")
        except ValueError:
            return f.replace(os.sep, "/")
    here = real_path(os.getcwd())
    return os.path.relpath(f, here).replace(os.sep, "/") if f.startswith(here + os.sep) else os.path.basename(f)


def real_path(path: str) -> str:
    """A path with every link resolved when the file it names exists, else the path as given made absolute: fortisc's
    `canonicalize`, falling back to `python_abspath`. A source read from a stream is named by the path it was given,
    never by what a link to the stream points at, so `/dev/stdin` behind a pipe is `stdin` on every backend and every
    run, not the pipe's changing `pipe:[N]` (LR 10.3; D-2134). Where the link resolves to a name that exists but is
    a stream all the same (macOS's `/dev/stdin` is `/dev/fd/0`, a pipe, a terminal or a socket), that name is not a
    file either, and the path as given names the source (D-2213)."""
    try:
        real = os.path.realpath(path, strict=True)
        mode = os.stat(real).st_mode
        if stat.S_ISREG(mode) or stat.S_ISDIR(mode):
            return real
    except OSError:
        pass
    return os.path.abspath(path)


# the rule a `runtime-failure` record cites on every backend: a failure's code, payload, origin and causes (LR 10.3)
# and its report (LR 10.6); a `defect` record cites LANG-10-06 (D-57.1), as fortis_runtime::failure::FAILURE_RULE
FAILURE_RULE = "LANG-10-07"


SCHEMAS: Dict[str, Dict[str, type]] = {
    "audit": {"kind": str, "event": str, "secret": str, "at": str},
    "coverage": {"kind": str, "module": str, "file": str, "lines": dict, "branches": dict, "failures": dict, "line_hits": list, "branch_hits": list, "failure_hits": list, "rule": str},
    # a failing `try main` (exactly one), each `report` (exactly one per execution of the statement)
    "runtime-failure": {"kind": str, "code": str, "message": str, "payload": dict, "origin": dict, "cause": list, "annotations": list, "reported_by": str, "rule": str},
    # the observation frame of one activation of a function carrying @observe(Schema) (13)
    "observation-frame": {"kind": str, "schema": str, "function": str, "fields": dict, "outcome": str, "truncated": list, "start": int, "duration": int, "rule": str},
    # one `record Name(...)` execution (13)
    "observation-event": {"kind": str, "schema": str, "fields": dict, "rule": str},
    # one test or property case (14): status pass | fail | error, evidence from the failing `expect`
    "test-result": {"kind": str, "test": str, "case": str, "status": str, "evidence": dict, "rule": str},
    # a property's or fuzz target's failing input, minimised, with what replays it (Programme 8.2, 8.3; PROG-TST-02)
    "property-failure": {"protocol": int, "domain": dict, "inputs": dict, "attempts": int, "budget_ended": bool, "kind": str, "test": str, "mode": str, "seed": str, "case": str, "original": dict, "minimal": dict, "shrinks": int,
                         "evidence": dict, "replay": str, "rule": str},
    # the end of a test run: the cases that passed and failed (PROG-TST-01)
    "test-summary": {"kind": str, "passed": int, "failed": int, "rule": str},
    # one mutant of `test --mutants` and its verdict, killed | survived | no-coverage | timeout | stillborn (R29);
    # `hint` is a string for a survivor whose operator gives one, else null
    "mutant": {"kind": str, "id": str, "file": str, "line": int, "column": int, "operator": str, "original": str,
               "mutated": str, "status": str, "hint": (str, type(None)), "rule": str},
    # the end of a mutation run: each verdict's count and the score, killed and timed out of the killable (R29)
    "mutation-summary": {"kind": str, "mutants": int, "killed": int, "survived": int, "no_coverage": int,
                         "timeout": int, "stillborn": int, "score": str, "rule": str},
    # a never-polled future discarded, or a task cancelled before it started (12.3)
    "task-lifecycle": {"kind": str, "function": str, "state": str, "rule": str},
    # a detached task completed: what its supervisor observes (12.6)
    "task-completion": {"kind": str, "task": str, "outcome": str, "rule": str},
    # a defect terminated the main task (10.8): the program exits 3 and no completion value exists
    "defect": {"kind": str, "class": str, "task": str, "rule": str},
    # one `log.info|warn|error(message, ...)` execution (13, LANG-13-04): level info | warn | error, the writing
    # function, and (optional) `fields`, each named field's text (Q8, X-889), and, written through a request's
    # `Logger`, its `request` ID and `route` template (R11; X-909)
    "log": {"kind": str, "level": str, "message": str, "function": str, "rule": str},
    # the host's one record per request (R11; X-909): its ID, method, route template, status and duration in decimal
    # seconds, and (optional) the failure code of a request that failed
    "access": {"kind": str, "request": str, "method": str, "route": str, "status": int, "duration": str, "rule": str},
    # the host's one record per run of a job or schedule when it ends (Platform 5.5; X-1410), as `access` is per request:
    # the job's module-qualified name, `trigger` queue | schedule and `outcome` succeeded | retrying | failed | skipped;
    # a run's ID, attempt and duration in decimal seconds (none for a skipped occurrence), the failure's code, and the
    # seconds until the next attempt when retrying
    "job": {"kind": str, "job": str, "trigger": str, "outcome": str, "rule": str},
    # the reporter's buffer overflowed (PROG-NFR-13): one visible record, the count of dropped records grows
    "buffer-overflow": {"kind": str, "bound": int, "dropped": int, "rule": str},
}


def never_dropped(rec: dict) -> bool:
    """A record the reporter's bound never drops (LR 15; D-1871, X-1274): a defect's, and the report of a failure
    escaping `main` (4.6, 10.8), each of which ends the run or its task and gives the exit status. fortis-native's and
    fortis-vm's `never_dropped`."""
    return rec.get("kind") == "defect" or (rec.get("kind") == "runtime-failure" and rec.get("reported_by") == "main")


class RecordError(Exception):
    pass


def field_text(canonical: str) -> str:
    """A log field's text (13, Q8; X-889): its value's canonical text (6.10), a JSON string as its own content."""
    return json.loads(canonical) if canonical.startswith('"') else canonical


def request_log(level: str, message: str, function: str, fields: Dict[str, str], request: str, route: str) -> Dict[str, Any]:
    """The `log` record a request's `Logger` writes (R11, MM-RID; X-909): the statement's record with the request's ID
    and route template; the server writes it like any record."""
    rec: Dict[str, Any] = {"kind": "log", "level": level, "message": message, "function": function, "rule": "LANG-13-04"}
    if fields:
        rec["fields"] = dict(fields)
    rec["request"], rec["route"] = request, route
    from interpreter.tracing import current_trace
    trace = current_trace()
    if trace is not None: rec["trace"] = trace
    return validate(rec)


def job(name: str, trigger: str, outcome: str, run: Optional[str] = None, attempt: Optional[int] = None,
        duration_ns: Optional[int] = None, failure: Optional[str] = None, retry_ns: Optional[int] = None) -> Dict[str, Any]:
    """The host's `job` record, one per run's attempt when it ends and one per skipped occurrence (Platform 5.5;
    X-1410): a payload is never written, as a request's body never is."""
    from interpreter.metrics import seconds
    rec: Dict[str, Any] = {"kind": "job", "job": name, "trigger": trigger, "outcome": outcome, "rule": "PLAT-05-06"}
    if run is not None:
        rec["run"] = run
    if attempt is not None:
        rec["attempt"] = attempt
    if duration_ns is not None:
        rec["duration"] = seconds(max(0, duration_ns))
    if failure is not None:
        rec["failure"] = failure
    if retry_ns is not None:
        rec["retry"] = seconds(max(0, retry_ns))
    from interpreter.tracing import current_trace
    trace = current_trace()
    if trace is not None: rec["trace"] = trace
    return validate(rec)


def job_log(level: str, message: str, function: str, fields: Dict[str, str], name: str, run: Optional[str]) -> Dict[str, Any]:
    """The `log` record a run's `Logger` writes (`run.log.info(...)`; Platform 5.5, 6.6): the statement's record with
    the job's name and the run's ID, as a request's logger adds its ID and route; the host's own records about a job
    (`job.dropped`, a run still running at the deadline) name it so too."""
    rec: Dict[str, Any] = {"kind": "log", "level": level, "message": message, "function": function, "rule": "LANG-13-04"}
    if fields:
        rec["fields"] = dict(fields)
    rec["job"] = name
    if run is not None:
        rec["run"] = run
    from interpreter.tracing import current_trace
    trace = current_trace()
    if trace is not None: rec["trace"] = trace
    return validate(rec)


def access(request: str, method: str, route: str, status: int, duration_ns: int, failure: Optional[str] = None) -> Dict[str, Any]:
    """The host's access record, one per request (R11; X-909): the route is its template, never the raw path, and
    the duration is decimal seconds, exactly (the metrics' `seconds`)."""
    from interpreter.metrics import seconds
    rec: Dict[str, Any] = {"kind": "access", "request": request, "method": method, "route": route, "status": status,
                           "duration": seconds(duration_ns), "rule": "PLAT-04-06"}
    from interpreter.tracing import current_trace
    trace = current_trace()
    if trace is not None: rec["trace"] = trace
    if failure is not None:
        rec["failure"] = failure
    return validate(rec)


def json_line(rec: Dict[str, Any]) -> str:
    """A runtime record's JSON line, and a test run's own (`test-summary`, `coverage`, `mutant`), as `--format json`
    writes it: keys sorted, compact (no space after `,` and `:`), and ASCII, each other character a `\\uXXXX` escape,
    the same bytes on every backend (X-1295); fortis_runtime::records::json_line."""
    import diagnostics
    return diagnostics.record_json(rec, ascii=True)


def lines(rec: Dict[str, Any]) -> Tuple[str, str]:
    """A record's two forms: the JSON line written off a terminal and the text line written on one."""
    return json_line(rec), render(rec)


def validate(rec: Dict[str, Any]) -> Dict[str, Any]:
    kind = rec.get("kind")
    if kind == "coverage":
        import diagnostics
        errors = diagnostics.validate_coverage(rec)
        if errors: raise RecordError("; ".join(errors))
    schema = SCHEMAS.get(kind)
    if schema is None:
        raise RecordError(f"unknown record kind {kind!r}")
    for k, t in schema.items():
        if k not in rec:
            raise RecordError(f"{kind} record lacks `{k}`")
        if not isinstance(rec[k], t):
            expected = " or ".join(x.__name__ for x in t) if isinstance(t, tuple) else t.__name__
            raise RecordError(f"{kind} record field `{k}` is {type(rec[k]).__name__}, expected {expected}")
    if kind == "observation-frame":
        for field in ("start", "duration"):
            if type(rec[field]) is not int or rec[field] < 0:
                raise RecordError(f"{kind} record field `{field}` must be a non-negative integer")
    optional = ({"capabilities": list, "seed": str, "clock": str, "printed": list} if kind == "test-result"
                else {"task": str} if kind == "runtime-failure" else {"fields": dict, "request": str, "route": str, "job": str, "run": str, "trace": str} if kind == "log" else {"failure": str, "client": str, "scheme": str, "timeout": bool, "trace": str} if kind == "access"
                else {"run": str, "attempt": int, "duration": str, "failure": str, "retry": str, "trace": str} if kind == "job" else {})
    for k, t in optional.items():
        if k in rec and (not isinstance(rec[k], t) or t is list and not all(isinstance(x, str) for x in rec[k])
                         or t is dict and not all(isinstance(x, str) for x in rec[k].values())):
            raise RecordError(f"{kind} record field `{k}` has the wrong type")
    extra = set(rec) - set(schema) - set(optional)
    if extra:
        raise RecordError(f"{kind} record has unknown fields {sorted(extra)}")
    return rec


def failure_text(rec: Dict[str, Any]) -> str:
    """A `runtime-failure` record's text: `failure CODE in FUNCTION at FILE:LINE (FIELD: VALUE, ...): MESSAGE`, then
    one `  note: ...` line per annotation, oldest first (10.6; D-57.10). The place is left out for a failure with no
    line in the program, the payload when it is empty and the message when it is empty. Every text in it goes through
    `text_value`, the code and the place as well as the payload, the message and the notes: an `error`'s code is the
    program's text too (X-1295; D-1961). fortis_runtime's `failure_text` is the same rule, for the VM and native code."""
    origin = rec["origin"]
    text = f"failure {text_value(rec['code'])} in {text_value(origin.get('function', ''))}"
    if origin.get("line"):
        text += f" at {text_value(origin.get('file', ''))}:{origin['line']}"
    pay = ", ".join(f"{a}: {text_value(b)}" for a, b in rec["payload"].items())
    text += (f" ({pay})" if pay else "") + (f": {text_value(rec['message'])}" if rec["message"] else "")
    return text + "".join(f"\n  note: {text_value(a)}" for a in rec["annotations"])


_NAMED_ESCAPES = {"\n": "\\n", "\t": "\\t", "\r": "\\r", "\0": "\\0"}


def text_value(text: str) -> str:
    """A program's text as a record's text form shows it (LR 10.3, 13; X-1228, D-1759): each control character
    (Unicode category Cc: C0, DEL and C1) and the line and paragraph separators U+2028 and U+2029 are escaped, so one
    record's text never breaks a line, starts another record's line or drives the terminal (X-1295; D-1962). The line
    feed, tab, carriage return and NUL are written as Fortis writes them (`\\n`, `\\t`, `\\r`, `\\0`); any other as
    `\\u{HEX}`. A backslash is kept. fortis_runtime's `text_value` is the same rule; the JSON record keeps the
    characters themselves."""
    if not any(_control(c) for c in text):
        return text
    return "".join(_NAMED_ESCAPES.get(c) or (f"\\u{{{ord(c):x}}}" if _control(c) else c) for c in text)


def _control(c: str) -> bool:
    """Whether a record's text escapes `c` (`text_value`): a control character (Cc), or U+2028 or U+2029 (Zl, Zp),
    which end a line for a reader that splits on Unicode's line boundaries (`str.splitlines`). fortis_runtime's
    `failure::escaped` is the same rule."""
    o = ord(c)
    return o < 0x20 or 0x7f <= o <= 0x9f or o in (0x2028, 0x2029)


def input_text(domain: Any, value: Any) -> str:
    """A property's input as its record's text shows it (Programme 8.2; X-1295, D-1960): the value's JSON with each
    object's keys in the order the input was made, which its domain gives: a record's or a class's fields as the
    domain lists them (the property's parameters, for the whole input), an enum value's `variant` before its `fields`.
    A key the domain does not name follows, sorted. Every string is written as every runtime record's JSON writes it
    (`json.dumps`, ASCII only), so no input breaks the record's line. fortis_vm::render::input_text is the same rule."""
    return json.dumps(_made(domain, value))


def _made(d: Any, v: Any) -> Any:
    """`v` with each object's keys in the order its domain `d` makes them (`input_text`)."""
    kind = d.get("kind") if isinstance(d, dict) else None
    sub = lambda key: d.get(key) if isinstance(d, dict) else None
    pairs = lambda key: [(p[0], p[1] if len(p) > 1 else None) for p in (sub(key) or []) if isinstance(p, list) and p and isinstance(p[0], str)]
    if kind == "newtype":
        return _made(sub("value"), v)
    if kind == "optional" and v is not None:
        return _made(sub("item"), v)
    if isinstance(v, list):
        if kind == "map":
            return [[_made(sub("key" if j == 0 else "value"), y) for j, y in enumerate(x)] if isinstance(x, list) else _made(None, x) for x in v]
        return [_made(sub("item"), x) for x in v]
    if isinstance(v, dict):
        if kind in ("record", "class"):
            keys = pairs("fields")
        elif kind == "enum":
            shape = next((t for n, t in pairs("variants") if n == v.get("variant")), None)
            keys = [("variant", None), ("fields", shape)]
        else:
            keys = []
        keys = [(k, t) for k, t in keys if k in v]
        keys += [(k, None) for k in sorted(v) if all(k != seen for seen, _ in keys)]
        out = {}
        for k, t in keys:
            if kind == "tuple" and k == "tuple" and isinstance(v[k], list):
                shapes = sub("items") or []
                out[k] = [_made(shapes[j] if j < len(shapes) else None, x) for j, x in enumerate(v[k])]
            else:
                out[k] = _made(t, v[k])
        return out
    return v


def shown(rec: Dict[str, Any], stream) -> str:
    """The record's text for a stream, its parts in colour on a terminal (X-1363)."""
    import record_colour
    return record_colour.paint(render(rec), stream)


def render(rec: Dict[str, Any]) -> str:
    """The text a person sees, carrying nothing the record does not. Every text a program supplies (a payload value, a
    message, a note, a log's or an observation's field value, a test's name, case and evidence, a snapshot's changed
    lines) is written through `text_value` (X-1228; D-1917). fortis_vm::render::record_text is the same rule, kind for
    kind, for `fortis run --vm` and `fortisc test` (D-1915); tests/cases/runtime/record_text.json is the arbiter."""
    k = rec["kind"]
    t = lambda key: text_value(str(rec[key]))
    if k == "audit":
        return f"audit {t('event')} {t('secret')} at {t('at')}"
    if k == "coverage":
        from interpreter.coverage import render
        return render(rec)
    if k == "runtime-failure":
        return failure_text(rec)
    if k == "observation-frame":
        shown = ", ".join(f"{a}={text_value(b)}" for a, b in rec["fields"].items())
        return f"frame {t('schema')} of {t('function')} [{t('outcome')}]" + (f": {shown}" if shown else "")
    if k == "observation-event":
        shown = ", ".join(f"{a}={text_value(b)}" for a, b in rec["fields"].items())
        return f"event {t('schema')}" + (f": {shown}" if shown else "")
    if k == "log":
        shown = ", ".join(f"{a}: {text_value(b)}" for a, b in rec.get("fields", {}).items())
        where = f" [request {t('request')} {t('route')}]" if "request" in rec else (f" [job {t('job')}" + (f" run {t('run')}" if "run" in rec else "") + "]") if "job" in rec else ""
        return f"{t('level')}: {t('message')}" + (f" ({shown})" if shown else "") + where
    if k == "access":
        failed = f" failed {t('failure')}" if "failure" in rec else ""
        return f"access: {t('method')} {t('route')} {rec['status']} in {t('duration')}s{failed} [request {t('request')}]"
    if k == "job":
        if rec["outcome"] == "skipped":
            return f"job: {t('job')} skipped"
        retry = f" in {t('retry')}s" if "retry" in rec else ""
        failed = f" failed {t('failure')}" if "failure" in rec else ""
        return f"job: {t('job')} attempt {rec['attempt']} {t('outcome')}{retry} after {t('duration')}s{failed} [run {t('run')}]"
    if k == "defect":
        return f"defect {t('class')} terminated task {t('task')}"
    if k == "buffer-overflow":
        return f"observation buffer overflow: bound {rec['bound']}, {rec['dropped']} record(s) dropped"
    if k == "task-lifecycle":
        return f"task {t('function')}: {t('state')}"
    if k == "task-completion":
        return f"task {t('task')} completed: {t('outcome')}"
    if k == "test-result":
        case = f" / {t('case')}" if rec["case"] else ""
        ev = rec["evidence"]
        shown = lambda key: text_value(str(ev[key]))
        detail = (f": expected {shown('expected')}, actual {shown('actual')}" + (f" (line {ev['line']})" if "line" in ev else "")) if "actual" in ev else ""
        changes = "".join(f"\n  {text_value(d)}" for d in ev.get("diff", []))      # a snapshot's changed lines (14, X-861)
        return f"{rec['status'].upper()} {t('test')}{case}{detail}{changes}"
    if k == "property-failure":
        # each input in the order its property declares its parameters, on every runner (D-1960)
        return (f"  minimal failing input ({t('mode')} seed {t('seed')}, {rec['shrinks']} shrinks from {input_text(rec['domain'], rec['original'])}): "
                f"{input_text(rec['domain'], rec['minimal'])}\n  replay: {t('replay')}")
    return str(rec)
