"""The Prometheus text format, version 0.0.4, read back (Platform 6.6 and 6.8; X-1412): what `/metrics` serves, as a
list of families, each with its samples. `fortis metrics` reads a running service with it, and the truth check
(conformance/tools/telemetry_definition_check.py) reads every scrape with it; tests/cases/telemetry/exposition.json
holds its rows, and every expected text of tests/cases/telemetry/metrics.json and histograms.json, which the
interpreter and fortis-runtime write byte for byte, reads back through it to the same bytes.

It reads any service's exposition, not only a Fortis one, and refuses what it cannot read rather than half-read it:
`read` raises `ExpositionError`, with the line, on anything outside the format. A value keeps its text and is read
as a `Decimal`, so arithmetic on it is exact; `histograms` groups a histogram family's samples into series and refuses
one whose buckets do not add up.

    exposition = read(text)
    for family in exposition.families:          # in the order the text gives them
        family.name, family.type, family.help   # `counter`, `gauge`, `histogram`, `summary` or `untyped`
        for sample in family.samples:
            sample.name, sample.labels, sample.value, sample.number()
    for series in histograms(exposition.family("http_request_duration_seconds")):
        series.labels, series.buckets, series.sum, series.count
"""
from __future__ import annotations

import re
from dataclasses import dataclass, field
from decimal import Decimal, InvalidOperation
from typing import Dict, Iterator, List, Optional, Tuple

TYPES = ("counter", "gauge", "histogram", "summary", "untyped")
METRIC_NAME = re.compile(r"[a-zA-Z_:][a-zA-Z0-9_:]*")
LABEL_NAME = re.compile(r"[a-zA-Z_][a-zA-Z0-9_]*")
# a sample's value: a Go float as the format allows it, or the three special values
VALUE = re.compile(r"[+-]?(?:(?i:inf(?:inity)?|nan)|(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)")
TIMESTAMP = re.compile(r"-?[0-9]+")
# the samples a family of each type writes, beside its own name
SUFFIXES = {"histogram": ("_bucket", "_sum", "_count"), "summary": ("_sum", "_count")}


class ExpositionError(ValueError):
    """Text the reader cannot read: `line` (from 1) and what is wrong."""

    def __init__(self, line: int, message: str):
        super().__init__(f"line {line}: {message}")
        self.line, self.message = line, message


@dataclass(frozen=True)
class Sample:
    name: str                                   # as written: `http_request_duration_seconds_bucket`
    labels: Tuple[Tuple[str, str], ...]         # in written order, unescaped
    value: str                                  # as written: `12`, `0.012`, `+Inf`
    timestamp: Optional[int] = None             # milliseconds, when written
    line: int = 0

    def number(self) -> Decimal:
        """The value, exactly: `Decimal("Infinity")` for `+Inf`, `Decimal("NaN")` for `NaN`."""
        return Decimal(self.value)

    def label(self, name: str) -> Optional[str]:
        return next((v for k, v in self.labels if k == name), None)

    def label_map(self) -> Dict[str, str]:
        return dict(self.labels)

    def key(self) -> str:
        """The series as the exposition writes its name and labels: `http_requests_total{method="GET",route="/"}`."""
        return self.name + labels_text(self.labels)


@dataclass
class Family:
    name: str
    type: str = "untyped"
    help: Optional[str] = None
    samples: List[Sample] = field(default_factory=list)
    line: int = 0
    typed: bool = False                         # whether a TYPE line gave its type

    def owns(self, sample_name: str) -> bool:
        """Whether a sample of this name belongs to the family: its own name, or a suffix its type writes."""
        if sample_name == self.name:
            return self.type not in ("histogram",)
        return any(sample_name == self.name + s for s in SUFFIXES.get(self.type, ()))


@dataclass
class Exposition:
    families: List[Family] = field(default_factory=list)

    def family(self, name: str) -> Optional[Family]:
        return next((f for f in self.families if f.name == name), None)

    def names(self) -> List[str]:
        return [f.name for f in self.families]

    def samples(self) -> Iterator[Tuple[Family, Sample]]:
        for f in self.families:
            for s in f.samples:
                yield f, s


@dataclass(frozen=True)
class Histogram:
    """One series of a histogram family: its labels without `le`, its cumulative buckets with their upper bounds
    (the last `+Inf`), its sum and its count."""
    labels: Tuple[Tuple[str, str], ...]
    buckets: Tuple[Tuple[Decimal, Decimal], ...]
    sum: Decimal
    count: Decimal

    def label_map(self) -> Dict[str, str]:
        return dict(self.labels)


def unescape(text: str, line: int, quote: bool) -> str:
    """A label value (`quote`: `\\\\`, `\\"` and `\\n`) or a HELP text (`\\\\` and `\\n`) read back. Any other
    backslash is kept as written, as Prometheus keeps it."""
    out, i = [], 0
    while i < len(text):
        c = text[i]
        if c == "\\" and i + 1 < len(text):
            n = text[i + 1]
            if n == "\\":
                out.append("\\")
            elif n == "n":
                out.append("\n")
            elif n == '"' and quote:
                out.append('"')
            else:
                out.append("\\" + n)
            i += 2
            continue
        out.append(c)
        i += 1
    return "".join(out)


def escape(value: str) -> str:
    """A label value as the format writes it: backslash, double quote and line feed escaped."""
    return value.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n")


def help_escape(value: str) -> str:
    """A HELP text as the format writes it: backslash and line feed escaped."""
    return value.replace("\\", "\\\\").replace("\n", "\\n")


def labels_text(pairs) -> str:
    return "{" + ",".join(f'{k}="{escape(v)}"' for k, v in pairs) + "}" if pairs else ""


def _labels(text: str, i: int, line: int) -> Tuple[Tuple[Tuple[str, str], ...], int]:
    """The label set that starts at `text[i] == "{"`, and the index after its `}`."""
    pairs: List[Tuple[str, str]] = []
    i += 1
    while True:
        while i < len(text) and text[i] in " \t":
            i += 1
        if i < len(text) and text[i] == "}":
            return tuple(pairs), i + 1
        m = LABEL_NAME.match(text, i)
        if not m:
            raise ExpositionError(line, f"a label name expected at column {i + 1}")
        name = m.group(0)
        i = m.end()
        while i < len(text) and text[i] in " \t":
            i += 1
        if i >= len(text) or text[i] != "=":
            raise ExpositionError(line, f"`=` expected after the label `{name}`")
        i += 1
        while i < len(text) and text[i] in " \t":
            i += 1
        if i >= len(text) or text[i] != '"':
            raise ExpositionError(line, f"a quoted value expected for the label `{name}`")
        j = i + 1
        while j < len(text) and text[j] != '"':
            j += 2 if text[j] == "\\" else 1
        if j >= len(text):
            raise ExpositionError(line, f"the value of the label `{name}` is not closed")
        if any(k == name for k, _ in pairs):
            raise ExpositionError(line, f"the label `{name}` is given twice")
        pairs.append((name, unescape(text[i + 1:j], line, True)))
        i = j + 1
        while i < len(text) and text[i] in " \t":
            i += 1
        if i < len(text) and text[i] == ",":
            i += 1
            continue
        if i < len(text) and text[i] == "}":
            return tuple(pairs), i + 1
        raise ExpositionError(line, f"`,` or `}}` expected after the label `{name}`")


def _sample(text: str, line: int) -> Sample:
    m = METRIC_NAME.match(text)
    if not m:
        raise ExpositionError(line, "a metric name expected")
    name, i = m.group(0), m.end()
    pairs: Tuple[Tuple[str, str], ...] = ()
    if i < len(text) and text[i] == "{":
        pairs, i = _labels(text, i, line)
    rest = text[i:].split()
    if not text[i:i + 1] in (" ", "\t") or not rest:
        raise ExpositionError(line, f"a value expected after `{name}`")
    if len(rest) > 2:
        raise ExpositionError(line, f"more than a value and a timestamp after `{name}`")
    if not VALUE.fullmatch(rest[0]):
        raise ExpositionError(line, f"`{rest[0]}` is not a value")
    stamp = None
    if len(rest) == 2:
        if not TIMESTAMP.fullmatch(rest[1]):
            raise ExpositionError(line, f"`{rest[1]}` is not a timestamp")
        stamp = int(rest[1])
    return Sample(name, pairs, rest[0], stamp, line)


def read(text: str) -> Exposition:
    """The exposition `text`, in the format's version 0.0.4. Raises `ExpositionError` on a line it cannot read, a
    second HELP or TYPE for a family, a TYPE after the family's first sample, a family whose samples are not together,
    and a series given twice."""
    out = Exposition()
    by_name: Dict[str, Family] = {}
    current: Optional[Family] = None
    closed: set = set()
    seen: set = set()
    for number, raw in enumerate(text.split("\n"), start=1):
        line = raw.rstrip("\r")
        stripped = line.strip(" \t")
        if not stripped:
            continue
        if stripped.startswith("#"):
            words = stripped[1:].lstrip(" \t").split(None, 2) if stripped[1:2] in (" ", "\t") else []
            if len(words) < 2 or words[0] not in ("HELP", "TYPE"):
                continue                                        # a comment
            keyword, name = words[0], words[1]
            if not METRIC_NAME.fullmatch(name):
                raise ExpositionError(number, f"`{name}` is not a metric name")
            fam = by_name.get(name)
            if fam is None:
                if name in closed:
                    raise ExpositionError(number, f"the family `{name}` is given again after another family")
                fam = Family(name, line=number)
                by_name[name] = fam
                out.families.append(fam)
            elif fam is not current:
                raise ExpositionError(number, f"the family `{name}` is given again after another family")
            if current is not None and current is not fam:
                closed.add(current.name)
            current = fam
            if keyword == "HELP":
                if fam.help is not None:
                    raise ExpositionError(number, f"a second HELP line for `{name}`")
                rest = stripped[1:].lstrip(" \t")[len("HELP"):].lstrip(" \t")[len(name):]
                fam.help = unescape(rest.lstrip(" \t"), number, False)
            else:
                if fam.typed:
                    raise ExpositionError(number, f"a second TYPE line for `{name}`")
                if fam.samples:
                    raise ExpositionError(number, f"the TYPE line for `{name}` follows its samples")
                kind = words[2].strip(" \t") if len(words) > 2 else ""
                if kind not in TYPES:
                    raise ExpositionError(number, f"`{kind}` is not a metric type")
                fam.type, fam.typed = kind, True
            continue
        sample = _sample(stripped, number)
        fam = current if current is not None and current.owns(sample.name) else None
        if fam is None:
            owner = next((f for f in out.families if f.owns(sample.name)), None)
            if owner is not None:
                raise ExpositionError(number, f"a sample of `{owner.name}` after another family")
            if sample.name in closed:
                raise ExpositionError(number, f"the family `{sample.name}` is given again after another family")
            fam = Family(sample.name, line=number)
            by_name[sample.name] = fam
            out.families.append(fam)
            if current is not None:
                closed.add(current.name)
            current = fam
        if fam.type == "histogram" and sample.name == fam.name + "_bucket" and sample.label("le") is None:
            raise ExpositionError(number, f"a bucket of `{fam.name}` without `le`")
        key = sample.key()
        if key in seen:
            raise ExpositionError(number, f"the series `{key}` is given twice")
        seen.add(key)
        fam.samples.append(sample)
    return out


def histograms(family: Family) -> List[Histogram]:
    """The series of a histogram family, in the order of their first sample. Raises `ExpositionError` when a series has
    no `+Inf` bucket, bounds that do not rise, counts that fall, or a `_count` other than its `+Inf` bucket."""
    if family.type != "histogram":
        raise ExpositionError(family.line, f"`{family.name}` is a {family.type}, not a histogram")
    order: List[Tuple[Tuple[str, str], ...]] = []
    parts: Dict[Tuple[Tuple[str, str], ...], dict] = {}
    for s in family.samples:
        own = tuple((k, v) for k, v in s.labels if not (k == "le" and s.name.endswith("_bucket")))
        part = parts.get(own)
        if part is None:
            part = parts[own] = {"buckets": [], "sum": None, "count": None, "line": s.line}
            order.append(own)
        if s.name.endswith("_bucket"):
            try:
                bound = Decimal(s.label("le"))
            except InvalidOperation:
                raise ExpositionError(s.line, f"`le` is `{s.label('le')}`, not a number") from None
            part["buckets"].append((bound, s.number()))
        elif s.name.endswith("_sum"):
            part["sum"] = s.number()
        else:
            part["count"] = s.number()
    out = []
    for own in order:
        part = parts[own]
        where = part["line"]
        buckets = part["buckets"]
        if not buckets or buckets[-1][0] != Decimal("Infinity"):
            raise ExpositionError(where, f"a series of `{family.name}` without its `+Inf` bucket")
        for (b0, c0), (b1, c1) in zip(buckets, buckets[1:]):
            if b1 <= b0:
                raise ExpositionError(where, f"the buckets of a series of `{family.name}` do not rise")
            if c1 < c0:
                raise ExpositionError(where, f"a bucket of a series of `{family.name}` counts less than the one before")
        if part["sum"] is None or part["count"] is None:
            raise ExpositionError(where, f"a series of `{family.name}` without its _sum or _count")
        if part["count"] != buckets[-1][1]:
            raise ExpositionError(where, f"a series of `{family.name}` whose _count is not its `+Inf` bucket")
        out.append(Histogram(own, tuple(buckets), part["sum"], part["count"]))
    return out


def text(exposition: Exposition) -> str:
    """The exposition written back as Fortis writes it: each family's HELP and TYPE, then its samples, labels joined
    by `,` with no spaces. Reading a Fortis exposition and writing it gives the same bytes."""
    out: List[str] = []
    for f in exposition.families:
        if f.help is not None:
            out.append(f"# HELP {f.name} {help_escape(f.help)}")
        if f.typed:
            out.append(f"# TYPE {f.name} {f.type}")
        for s in f.samples:
            out.append(s.key() + " " + s.value + ("" if s.timestamp is None else f" {s.timestamp}"))
    return "\n".join(out) + "\n" if out else ""
