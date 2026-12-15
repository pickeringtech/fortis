"""The job kit's validator (Platform 5.5; v1.1, X-1410).

The kit declares its aspects `job` and `schedule` in `fortis.jobs`; the generic aspect rules of LR 11.8 type each
application, and the HTTP kit's conversion (`checker/http.py` `limit_record`) turns `retry:`'s record into a `Retry`.
This module adds the kit's own rules, which the generic rules cannot state:

- `E-JOB-001`, an application's values: a schedule has exactly one of `every:` and `cron:`; `every:` is whole seconds,
  at least one; `cron:` is a cron text (`checker/cron.py`), naming the field at fault; `timeout:`, `backoff` and
  `maxBackoff` are positive, `backoff` at most `maxBackoff`; every value is a constant.
- `E-JOB-002`, the function's signature: a `@job` takes exactly one payload, a non-generic class or enum of the program
  implementing `Encodable` and `Decodable`; a `@schedule` none; besides it only `self` (a read loan), one `TaskContext`
  and any `Queue[U]`; it returns `Void`; it carries one job aspect and no HTTP one.

What the head's `jobs:` lists, and every `Queue[T]` its routes and jobs take, is the head's validator's
(`checker/heads.py`, `E-APP-002`, `E-APP-005`). The Rust peer is `compiler/crates/fortis-types/src/jobs.rs`; both run
tests/cases/jobs/aspects.json and give the same records."""
from __future__ import annotations

from typing import List, Optional, Tuple

from tree import direct_tokens, tokens

from checker import cron, http
from checker.types import Named

KIT = "fortis.jobs"
ASPECTS = ("job", "schedule")
RULE = "PLAT-05-06"
SECOND = 1_000_000_000
# a `Retry`'s defaults (the kit's declaration)
BACKOFF, MAX_BACKOFF = SECOND, 600 * SECOND


def kit_aspect(typer, use) -> Optional[object]:
    """The kit's `job` or `schedule` declaration the aspect `use` applies, through any specialisation, or None."""
    d = typer.table.get(direct_tokens(use)[1].text)
    seen = set()
    while d is not None and d.kind == "aspect" and d.name not in seen:
        seen.add(d.name)
        if d.module == KIT and d.name in ASPECTS:
            return d
        base = (d.aspect or {}).get("base")
        if base is None:
            return None
        d = d.aspect.get("base_decl") or typer.table.get(base[0])
    return None


def rec(typer, code: str, msg: str, tok, job: str, prop: str, subject: str) -> None:
    typer.rec(code, msg, RULE, tok, {"job": job, "property": prop, "subject": subject})


def _value(typer, e):
    """An argument's constant expression, through named constants and grouping."""
    return http.limit_value(e, lambda key: http.limit_constant(typer, key))


def _is_null(typer, e) -> bool:
    return e is None or [t.text for t in tokens(_value(typer, e))] == ["null"]


def _text(typer, e) -> Optional[str]:
    """A constant string's text: a literal, or a constant initialised with one."""
    ts = [t for t in tokens(_value(typer, e)) if t.kind not in ("NL", "NEWLINE")]
    return http.decoded_literal(ts[0]) if len(ts) == 1 else None


def _shown(e) -> str:
    return " ".join(t.text for t in tokens(e))


def check_values(typer, label: str, nm, aspect: str, bound) -> None:
    """E-JOB-001 for one application of `job` or `schedule` (Platform 5.5)."""
    def at(e):
        return tokens(e)[0] if e is not None and tokens(e) else nm

    def arg(pn):
        return bound[pn][0] if pn in bound else None

    def bad(msg, e, prop):
        rec(typer, "E-JOB-001", f"{label}: {msg} (Platform 5.5)", at(e), label, prop, _shown(e) if e is not None else "")

    if aspect == "schedule":
        every_e, cron_e = arg("every"), arg("cron")
        every_set, cron_set = not _is_null(typer, every_e), not _is_null(typer, cron_e)
        if every_set == cron_set:
            which = "both `every:` and `cron:`" if every_set else "neither `every:` nor `cron:`"
            bad(f"a schedule names exactly one of `every:` and `cron:`; `@schedule` here has {which}", cron_e if every_set else None, "schedule")
        elif every_set:
            d = http.limit_duration(typer, every_e)
            if d is None:
                bad("`every:` is a constant duration", every_e, "every")
            elif d < SECOND or d % SECOND:
                bad(f"`every:` is a duration of whole seconds, at least 1s; `{_shown(every_e)}` is not", every_e, "every")
        else:
            text = _text(typer, cron_e)
            if text is None:
                bad("`cron:` is a string literal or a constant one", cron_e, "cron")
            else:
                problem = cron.check(text)
                if problem is not None:
                    field, why = problem
                    rec(typer, "E-JOB-001", f"{label}: {why} (Platform 5.5)", at(cron_e), label, "cron", field)
    timeout_e = arg("timeout")
    if not _is_null(typer, timeout_e):
        d = http.limit_duration(typer, timeout_e)
        if d is None or d <= 0:
            bad("`timeout:` is a positive constant duration", timeout_e, "timeout")
    retry_e = arg("retry")
    if retry_e is not None:
        check_retry(typer, label, retry_e, bad)
    for pn in ("concurrency", "queue"):
        e = arg(pn)
        if e is not None and http.limit_integer(typer, e) is None:
            bad(f"`{pn}:` is a constant integer", e, pn)


def retry_fields(typer, e) -> Optional[List[Tuple[str, object]]]:
    """The fields `retry:` gives, as (name, expression), or None for a value that is no `Retry` record, constructor or
    `Retry.default()`."""
    v = _value(typer, e)
    texts = [t.text for t in tokens(v) if t.kind not in ("NL", "NEWLINE")]
    if texts[-3:] == ["default", "(", ")"] and len(texts) in (5, 7):
        return []                                    # `Retry.default()` or `alias.Retry.default()`
    kids = http.children(v)
    constructor = len(kids) >= 3 and http.name(kids[0]) == "typeRef" and getattr(kids[1], "text", None) == "(" and getattr(kids[-1], "text", None) == ")"
    if http.name(v) != "recordLit" and not constructor and not (texts and texts[0] == "{"):
        return None
    return http.limit_fields(v)


def check_retry(typer, label: str, e, bad) -> None:
    """`retry:`'s values: constant, `backoff` and `maxBackoff` positive and in order."""
    fields = retry_fields(typer, e)
    if fields is None:
        bad("`retry:` is a constant record, `{ attempts: 3, backoff: 2s }`", e, "retry")
        return
    given = dict(fields)
    if "attempts" in given and http.limit_integer(typer, given["attempts"]) is None:
        bad("`attempts` is a constant integer", given["attempts"], "attempts")
    durations = {}
    for key, default in (("backoff", BACKOFF), ("maxBackoff", MAX_BACKOFF)):
        if key not in given:
            durations[key] = default
            continue
        d = http.limit_duration(typer, given[key])
        if d is None or d <= 0:
            bad(f"`{key}` is a positive constant duration", given[key], key)
        else:
            durations[key] = d
    if len(durations) == 2 and durations["backoff"] > durations["maxBackoff"]:
        culprit = given.get("backoff") if "backoff" in given else given.get("maxBackoff")
        bad("`backoff` is at most `maxBackoff` (10min unless written)", culprit, "backoff")


# ---- the signature (E-JOB-002) ---------------------------------------------------------------------------------------
def kit_class(typer, t, name: str) -> bool:
    """Whether `t` is the kit's class `name` (`TaskContext`, `Queue`)."""
    d = typer.decl_of(http.peel(t))
    return d is not None and d.module == KIT and d.name == name


def payload_ok(typer, t) -> bool:
    """A payload's type: a class or enum of the program (not the standard library), without type arguments,
    implementing `Encodable` and `Decodable`."""
    if not isinstance(t, Named) or t.args:
        return False
    d = typer.decl_of(t)
    if d is None or d.kind not in ("class", "enum") or d.type_params or typer.dc.std_module_name(d.module):
        return False
    return typer.dc.implements(t, "Encodable") and typer.dc.implements(t, "Decodable")


def param_kind(typer, t) -> str:
    """What a parameter that is no job's own is, for the record."""
    p = http.peel(t)
    if http.kit_type(typer, p, ("Identity",)) is not None:
        return "a caller"
    d = typer.decl_of(p)
    if d is not None and d.module == http.KIT and d.name in ("RequestContext", "Logger", "Session"):
        return f"a {d.name}"
    if typer.is_authority(p):
        return "a capability or authority"
    return "a value no run is given"


def check_signature(typer, sig, label: str, nm, aspect: str) -> None:
    """E-JOB-002 for a function carrying `job` or `schedule` (Platform 5.5)."""
    def bad(msg, prop, subject):
        rec(typer, "E-JOB-002", f"{label}: {msg} (Platform 5.5)", nm, label, prop, subject)

    if sig.receiver in ("editable self", "owned self"):
        bad(f"a job takes `self`, a read loan of the state every request and run shares; this one takes `{sig.receiver}`", "receiver", sig.receiver)
    if sig.ret.show() not in ("Void", "<unknown>"):
        bad(f"a job returns nothing, since no one receives a run's result; this one returns {sig.ret.show()}", "result", sig.ret.show())
    payload = None
    task = None
    for pn, pt, _ in sig.params:
        if kit_class(typer, pt, "TaskContext"):
            if task is not None:
                bad(f"a job takes at most one TaskContext; `{task}` and `{pn}` are two", "parameter", pn)
            task = pn
            continue
        if kit_class(typer, pt, "Queue"):
            continue
        if aspect == "job" and payload is None:
            payload = pn
            if not payload_ok(typer, pt):
                bad(f"the payload `{pn}: {pt.show()}` is not a class or enum of the program, without type arguments, implementing Encodable and "
                    f"Decodable: the queue copies it as JSON (`derive Codec`)", "payload", pn)
            continue
        what = "a schedule takes no payload" if aspect == "schedule" else "a job takes one payload"
        bad(f"`{pn}: {pt.show()}` is {param_kind(typer, pt)}: {what}, besides `self`, one TaskContext and its queues, and takes what else it needs "
            f"through `self`", "parameter", pn)
    if aspect == "job" and payload is None:
        bad("a `@job` takes exactly one payload, the parameter whose type names the job: `func send(self, receipt: SendReceipt)`", "payload", "")


def check_job(typer, sig, label: str, use, nm, base, bound) -> None:
    """The kit's rules for one application of `job` or `schedule` (Platform 5.5), after the generic aspect rules have
    bound its arguments (LR 11.8): its values, and, at the function's first job aspect, its signature and its other
    aspects."""
    check_values(typer, label, nm, base.name, bound)
    uses = list(typer.current_aspects or [])
    firsts = [u for u in uses if kit_aspect(typer, u) is not None]
    if not firsts or firsts[0] is not use:
        return
    check_signature(typer, sig, label, nm, base.name)
    if len(firsts) > 1:
        rec(typer, "E-JOB-002", f"{label}: a function carries one of `@job` and `@schedule`, once (Platform 5.5)", direct_tokens(firsts[1])[1],
            label, "aspects", direct_tokens(firsts[1])[1].text)
    for u in uses:
        if http.kit_application(typer, u) is not None:
            rec(typer, "E-JOB-002", f"{label}: a job is not a route; split the route from the job it enqueues (Platform 5.5)", direct_tokens(u)[1],
                label, "aspects", direct_tokens(u)[1].text)
            break
