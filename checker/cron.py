"""The cron text of `@schedule(cron: "...")` (Platform 5.5; v1.1, X-1410): its parser, which both checkers run when a
program is checked (E-JOB-001 names the field at fault), and its next occurrence, which the interpreter's job runner
takes. The Rust peer is `fortis_runtime::cron`, which `fortis-types` and the runtime share; both run the rows of
tests/cases/jobs/cron.json, whose texts give the same verdicts and the same next occurrences in both languages.

A text is five fields separated by spaces or tabs, in UTC: minute (0-59), hour (0-23), day of month (1-31), month
(1-12, or JAN to DEC) and day of week (0-7, 0 and 7 both Sunday, or SUN to SAT), names in any letter case. A field
is `*`, a value, a range `a-b`, a step `*/n` or `a-b/n`, or a comma-separated list of those. Refused: a count of
fields other than five; a value or name out of its field's range; a range whose start is after its end; a step of 0
or wider than its field (more than its highest value less its lowest); a day of month and a day of week both written
other than `*` (cron would then run when either matches); a text that never fires (`0 0 30 2 *`). Not accepted: a
seconds field, `?`, `L`, `W`, `#`, `@daily` and the other macros, and `CRON_TZ`.

Only one day field may be restricted, so an occurrence is a minute whose minute, hour, month, day of month and day
of week are each in its field's set."""
from __future__ import annotations

from dataclasses import dataclass
from typing import FrozenSet, Optional, Tuple

# (name, lowest, highest, names of the values from the lowest)
FIELDS = (
    ("minute", 0, 59, None),
    ("hour", 0, 23, None),
    ("day of month", 1, 31, None),
    ("month", 1, 12, ("JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC")),
    ("day of week", 0, 7, ("SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT")),
)
# the most days each month has, February's in a leap year
MONTH_DAYS = (31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31)


@dataclass(frozen=True)
class Cron:
    minutes: FrozenSet[int]
    hours: FrozenSet[int]
    days: FrozenSet[int]
    months: FrozenSet[int]
    weekdays: FrozenSet[int]          # 0 to 6, Sunday 0


class CronError(Exception):
    """A text that is no cron text: `field` names the field at fault (`fields` for their count, `days` for both day
    fields restricted, `text` for a text that never fires), `message` says why."""

    def __init__(self, field: str, message: str):
        super().__init__(message)
        self.field = field
        self.message = message


def _value(text: str, index: int) -> int:
    name, lo, hi, names = FIELDS[index]
    if names is not None and text.upper() in names:
        return lo + names.index(text.upper())
    if not text or not text.isascii() or not text.isdigit():
        raise CronError(name, f"`{text}` is not a value of the {name} field: a number from {lo} to {hi}"
                        + (f" or a name from {names[0]} to {names[-1]}" if names else ""))
    v = int(text)
    if not lo <= v <= hi:
        raise CronError(name, f"{v} is outside the {name} field, {lo} to {hi}")
    return v


def _field(text: str, index: int) -> FrozenSet[int]:
    name, lo, hi, _ = FIELDS[index]
    out = set()
    for part in text.split(","):
        if not part:
            raise CronError(name, f"the {name} field `{text}` has an empty item in its list")
        base, slash, step_text = part.partition("/")
        if base == "*":
            start, end = lo, hi
        elif "-" in base:
            a, _, b = base.partition("-")
            start, end = _value(a or base, index), _value(b or base, index)
            if start > end:
                raise CronError(name, f"the range `{base}` of the {name} field starts after it ends")
        else:
            if slash:
                raise CronError(name, f"the step `{part}` of the {name} field applies to `*` or a range `a-b`")
            start = end = _value(base, index)
        step = 1
        if slash:
            if not step_text or not step_text.isascii() or not step_text.isdigit():
                raise CronError(name, f"the step of `{part}` in the {name} field is not a number")
            step = int(step_text)
            if step == 0 or step > hi - lo:
                raise CronError(name, f"the step {step} of the {name} field is not from 1 to {hi - lo}")
        out.update(range(start, end + 1, step))
    return frozenset(out)


def parse(text: str) -> Cron:
    """The cron text's sets, or CronError naming the field at fault."""
    fields = text.replace("\t", " ").split(" ")
    fields = [f for f in fields if f]
    if len(fields) != 5:
        raise CronError("fields", f"a cron text has five fields (minute, hour, day of month, month, day of week); "
                        f"`{text}` has {len(fields)}")
    sets = [_field(f, i) for i, f in enumerate(fields)]
    if fields[2] != "*" and fields[4] != "*":
        raise CronError("days", "the day of month and the day of week are both restricted, so cron would run on a day "
                        "either matches: write one of them as `*`, or write two schedules")
    weekdays = frozenset(d % 7 for d in sets[4])
    cron = Cron(sets[0], sets[1], sets[2], sets[3], weekdays)
    if not any(d <= MONTH_DAYS[m - 1] for m in cron.months for d in cron.days):
        raise CronError("text", f"`{text}` never fires: no month of its months has a day of its days")
    return cron


def check(text: str) -> Optional[Tuple[str, str]]:
    """None for a cron text, else (the field at fault, why)."""
    try:
        parse(text)
    except CronError as e:
        return e.field, e.message
    return None


# ---- occurrences ----------------------------------------------------------------------------------------------------
def _civil(days: int) -> Tuple[int, int, int]:
    """(year, month, day) of a day counted from 1970-01-01 (H. Hinnant's civil_from_days)."""
    z = days + 719468
    era = (z if z >= 0 else z - 146096) // 146097
    doe = z - era * 146097
    yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
    y = yoe + era * 400
    doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
    mp = (5 * doy + 2) // 153
    d = doy - (153 * mp + 2) // 5 + 1
    m = mp + 3 if mp < 10 else mp - 9
    return (y + 1 if m <= 2 else y), m, d


def _days(y: int, m: int, d: int) -> int:
    """The day counted from 1970-01-01 of a civil date (H. Hinnant's days_from_civil)."""
    y -= m <= 2
    era = (y if y >= 0 else y - 399) // 400
    yoe = y - era * 400
    doy = (153 * (m + (-3 if m > 2 else 9)) + 2) // 5 + d - 1
    doe = yoe * 365 + yoe // 4 - yoe // 100 + doy
    return era * 146097 + doe - 719468


# a text that fires fires within this many days (a 29 February at most eight years on)
HORIZON_DAYS = 366 * 9


def next_after(cron: Cron, seconds: int) -> int:
    """The first occurrence strictly after `seconds` (Unix time, UTC), in Unix seconds: a whole minute."""
    day, rest = divmod(seconds, 86400)
    minute = rest // 60 + 1                  # the first whole minute after the instant
    for _ in range(HORIZON_DAYS):
        if minute < 1440:
            y, m, d = _civil(day)
            weekday = (day + 4) % 7          # 1970-01-01 was a Thursday
            if m in cron.months and d in cron.days and weekday in cron.weekdays:
                for t in range(minute, 1440):
                    if t // 60 in cron.hours and t % 60 in cron.minutes:
                        return day * 86400 + t * 60
        day += 1
        minute = 0
    raise ValueError("a cron text that never fires")      # parse refuses one


def next_every(every_seconds: int, seconds: int) -> int:
    """The first occurrence of `every:` strictly after `seconds`: the next whole multiple of the period after the Unix
    epoch (Platform 5.5)."""
    return (seconds // every_seconds + 1) * every_seconds
