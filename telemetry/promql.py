"""A reader for the PromQL that dashboards and alert rules use, with Grafana's variables (Platform 6.8; PLAT-06-14;
X-1412): the query check (telemetry/querycheck.py) reads each query with it, and refuses what it cannot read.

It reads selectors (a metric name, `{matchers}` with `=`, `!=`, `=~`, `!~`, `__name__` and quoted names), ranges,
subqueries, `offset` and `@`; function calls; aggregations with `by` or `without` before or after their parentheses
and their parameter (`topk(5, …)`, `count_values("label", …)`, `quantile(0.9, …)`); binary operators with `bool`,
`on`, `ignoring`, `group_left` and `group_right`, at Prometheus's precedences; unary signs; numbers, strings,
parentheses and `#` comments. Grafana's variables stand where a dashboard puts them: `$var`, `${var}`,
`${var:format}` and `[[var]]` in a range, a number or a `by` list, and anywhere in a string, which the check reads
through the variable; `$__rate_interval`, `$__interval` and `$__range` are ranges. Grafana's variable queries,
`label_values(…)`, `label_names(…)`, `metrics(…)` and `query_result(…)`, are read by `variable_query`.

Every node carries its offset in the query text, so a record can say where in the query a name stands."""
from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import List, Optional, Tuple, Union

AGGREGATIONS = {"sum", "min", "max", "avg", "group", "stddev", "stdvar", "count", "count_values", "bottomk", "topk", "quantile",
                "limitk", "limit_ratio"}
PARAMETERISED = {"count_values", "bottomk", "topk", "quantile", "limitk", "limit_ratio"}
FUNCTIONS = {
    "abs", "absent", "absent_over_time", "acos", "acosh", "asin", "asinh", "atan", "atanh", "avg_over_time", "ceil", "changes",
    "clamp", "clamp_max", "clamp_min", "cos", "cosh", "count_over_time", "day_of_month", "day_of_week", "day_of_year",
    "days_in_month", "deg", "delta", "deriv", "double_exponential_smoothing", "exp", "first_over_time", "floor", "histogram_avg",
    "histogram_count", "histogram_fraction", "histogram_quantile", "histogram_stddev", "histogram_stdvar", "histogram_sum",
    "holt_winters", "hour", "idelta", "increase", "info", "irate", "label_join", "label_replace", "last_over_time", "ln",
    "log10", "log2", "mad_over_time", "max_over_time", "min_over_time", "minute", "month", "pi", "predict_linear",
    "present_over_time", "quantile_over_time", "rad", "rate", "resets", "round", "scalar", "sgn", "sin", "sinh", "sort",
    "sort_by_label", "sort_by_label_desc", "sort_desc", "sqrt", "stddev_over_time", "stdvar_over_time", "sum_over_time", "tan",
    "tanh", "time", "timestamp", "ts_of_first_over_time", "ts_of_last_over_time", "ts_of_max_over_time", "ts_of_min_over_time",
    "vector", "year",
}
# a function whose result has no labels of its argument
LABEL_FREE = {"vector", "time", "scalar", "pi", "day_of_month", "day_of_week", "day_of_year", "days_in_month", "hour", "minute",
              "month", "year"}
# binary operators by precedence, lowest first (Prometheus: or; and, unless; comparisons; + -; * / % atan2; ^)
PRECEDENCE = [("or",), ("and", "unless"), ("==", "!=", "<=", ">=", "<", ">"), ("+", "-"), ("*", "/", "%", "atan2"), ("^",)]
PREC = {op: n for n, ops in enumerate(PRECEDENCE) for op in ops}
COMPARISONS = {"==", "!=", "<=", ">=", "<", ">"}
SET_OPS = {"and", "or", "unless"}
KEYWORDS = {"by", "without", "on", "ignoring", "group_left", "group_right", "bool", "offset", "and", "or", "unless", "atan2"}
GRAFANA_RANGES = {"__rate_interval", "__interval", "__range", "__auto", "__interval_ms", "__range_s", "__range_ms"}
DURATION = re.compile(r"(?:[0-9]+(?:ms|s|m|h|d|w|y))+")
VARIABLE = re.compile(r"\$\{([A-Za-z0-9_.]+)(?::[A-Za-z0-9_]+)?\}|\$([A-Za-z0-9_]+)|\[\[([A-Za-z0-9_.]+)(?::[A-Za-z0-9_]+)?\]\]")
LABEL = re.compile(r"[a-zA-Z_][a-zA-Z0-9_]*")
NAME = re.compile(r"[a-zA-Z_:][a-zA-Z0-9_:]*")
NUMBER = re.compile(r"0[xX][0-9a-fA-F]+|(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?|(?i:inf|nan)\b")


class PromQLError(Exception):
    def __init__(self, message: str, offset: int):
        super().__init__(message)
        self.message, self.offset = message, offset


@dataclass
class Matcher:
    label: str
    op: str
    value: str
    offset: int              # the label's
    value_offset: int        # the value's opening quote


@dataclass
class Selector:
    name: Optional[str]
    offset: int
    matchers: List[Matcher] = field(default_factory=list)
    range: Optional[str] = None


@dataclass
class Number:
    text: str
    offset: int


@dataclass
class String:
    value: str
    offset: int


@dataclass
class Variable:
    name: str
    offset: int


@dataclass
class Call:
    func: str
    offset: int
    args: List["Expr"]


@dataclass
class Aggregate:
    op: str
    offset: int
    expr: "Expr"
    param: Optional["Expr"] = None
    grouping: Optional[List[Tuple[str, int]]] = None   # None: no `by` or `without`
    without: bool = False


@dataclass
class Binary:
    op: str
    offset: int
    lhs: "Expr"
    rhs: "Expr"
    bool: bool = False
    matching: Optional[List[Tuple[str, int]]] = None   # on(...) or ignoring(...)
    ignoring: bool = False
    group: Optional[List[Tuple[str, int]]] = None      # group_left(...) or group_right(...)
    group_side: Optional[str] = None


@dataclass
class Unary:
    op: str
    offset: int
    expr: "Expr"


@dataclass
class Paren:
    expr: "Expr"
    offset: int


@dataclass
class Subquery:
    expr: "Expr"
    offset: int
    range: str
    step: Optional[str]


Expr = Union[Selector, Number, String, Variable, Call, Aggregate, Binary, Unary, Paren, Subquery]


class Parser:
    def __init__(self, text: str):
        self.text = text
        self.i = 0

    def err(self, message: str, at: Optional[int] = None) -> PromQLError:
        return PromQLError(message, self.i if at is None else at)

    def ws(self) -> None:
        t = self.text
        while self.i < len(t):
            if t[self.i] in " \t\r\n":
                self.i += 1
            elif t[self.i] == "#":
                while self.i < len(t) and t[self.i] != "\n":
                    self.i += 1
            else:
                return

    def peek(self, s: str) -> bool:
        self.ws()
        return self.text.startswith(s, self.i)

    def eat(self, s: str) -> bool:
        if self.peek(s):
            self.i += len(s)
            return True
        return False

    def expect(self, s: str, what: str = "") -> None:
        if not self.eat(s):
            found = self.text[self.i:self.i + 12] or "the end"
            raise self.err(f"expected `{s}`{what}, found `{found}`" if found != "the end" else f"expected `{s}`{what} before the end")

    def word(self) -> Optional[str]:
        self.ws()
        m = NAME.match(self.text, self.i)
        return m.group(0) if m else None

    def keyword(self, kw: str) -> bool:
        self.ws()
        m = NAME.match(self.text, self.i)
        if m and m.group(0) == kw:
            self.i = m.end()
            return True
        return False

    # -- the expression -------------------------------------------------------------------------------------------

    def query(self) -> Expr:
        self.ws()
        if self.i >= len(self.text):
            raise self.err("an empty query")
        e = self.binary(0)
        self.ws()
        if self.i < len(self.text):
            raise self.err(f"unexpected `{self.text[self.i:self.i + 12]}` after a whole expression")
        return e

    def binary_op(self) -> Optional[str]:
        self.ws()
        t = self.text
        for op in ("==", "!=", "<=", ">=", "=~", "!~"):
            if t.startswith(op, self.i):
                return op if op in PREC else None
        c = t[self.i:self.i + 1]
        if c in ("+", "-", "*", "/", "%", "^", "<", ">"):
            return c
        w = self.word()
        if w in ("and", "or", "unless", "atan2"):
            return w
        return None

    def binary(self, level: int) -> Expr:
        lhs = self.unary()
        while True:
            op = self.binary_op()
            if op is None or PREC[op] < level:
                return lhs
            at = self.i
            self.i += len(op)
            node = Binary(op, at, lhs, None)
            if self.keyword("bool"):
                if op not in COMPARISONS:
                    raise self.err("`bool` follows only a comparison", at)
                node.bool = True
            for kw in ("on", "ignoring"):
                if self.keyword(kw):
                    node.matching, node.ignoring = self.labels(kw), kw == "ignoring"
                    break
            for kw in ("group_left", "group_right"):
                if self.keyword(kw):
                    if node.matching is None:
                        raise self.err(f"`{kw}` needs `on` or `ignoring` before it", at)
                    node.group, node.group_side = (self.labels(kw) if self.peek("(") else []), kw
                    break
            # `^` is right-associative; every other operator is left-associative
            node.rhs = self.binary(PREC[op] if op == "^" else PREC[op] + 1)
            lhs = node

    def unary(self) -> Expr:
        self.ws()
        c = self.text[self.i:self.i + 1]
        if c in ("-", "+"):
            at = self.i
            self.i += 1
            return Unary(c, at, self.binary(PREC["^"]))
        return self.postfix(self.primary())

    def postfix(self, e: Expr) -> Expr:
        while True:
            if self.peek("[") and not self.text.startswith("[[", self.i) or (self.peek("[[") and self.text.startswith("[[[", self.i)):
                at = self.i
                self.i += 1
                rng = self.duration("a range")
                if self.eat(":"):
                    step = None if self.peek("]") else self.duration("a step")
                    self.expect("]")
                    e = Subquery(e, at, rng, step)
                    continue
                self.expect("]")
                if not isinstance(e, Selector) or e.range is not None:
                    raise self.err("a range follows only a selector; use a subquery, [range:step], for an expression", at)
                e.range = rng
                continue
            if self.keyword("offset"):
                self.ws()
                self.eat("-")
                self.duration("an offset")
                continue
            if self.eat("@"):
                self.ws()
                m = NUMBER.match(self.text, self.i)
                if m:
                    self.i = m.end()
                elif self.keyword("start") or self.keyword("end"):
                    self.expect("(")
                    self.expect(")")
                else:
                    raise self.err("`@` takes a Unix time, start() or end()")
                continue
            return e

    def duration(self, what: str) -> str:
        self.ws()
        at = self.i
        v = self.variable()
        if v is not None:
            return "$" + v.name
        m = DURATION.match(self.text, self.i)
        if not m:
            raise self.err(f"{what} must be a duration such as 5m or a Grafana variable such as $__rate_interval", at)
        self.i = m.end()
        return m.group(0)

    def variable(self) -> Optional[Variable]:
        self.ws()
        m = VARIABLE.match(self.text, self.i)
        if not m:
            return None
        self.i = m.end()
        return Variable(m.group(1) or m.group(2) or m.group(3), m.start())

    def labels(self, what: str) -> List[Tuple[str, int]]:
        self.expect("(", f" after `{what}`")
        out = []
        while not self.eat(")"):
            self.ws()
            at = self.i
            v = self.variable()
            if v is not None:
                out.append(("$" + v.name, at))
            else:
                m = LABEL.match(self.text, self.i)
                if m:
                    self.i = m.end()
                    out.append((m.group(0), at))
                elif self.text.startswith(('"', "'"), self.i):
                    out.append((self.string(), at))
                else:
                    raise self.err(f"expected a label name in `{what}(…)`")
            if not self.eat(","):
                self.expect(")", f" to close `{what}(…)`")
                break
        return out

    def string(self) -> str:
        self.ws()
        t, at = self.text, self.i
        q = t[at:at + 1]
        if q == "`":
            end = t.find("`", at + 1)
            if end < 0:
                raise self.err("a string is not closed", at)
            self.i = end + 1
            return t[at + 1:end]
        if q not in ('"', "'"):
            raise self.err("expected a string", at)
        out, j = [], at + 1
        while j < len(t):
            c = t[j]
            if c == q:
                self.i = j + 1
                return "".join(out)
            if c == "\n":
                break
            if c == "\\":
                e = t[j + 1:j + 2]
                simple = {"a": "\a", "b": "\b", "f": "\f", "n": "\n", "r": "\r", "t": "\t", "v": "\v", "\\": "\\", '"': '"', "'": "'"}
                if e in simple:
                    out.append(simple[e])
                    j += 2
                    continue
                n = {"x": 2, "u": 4, "U": 8}.get(e)
                if n and re.fullmatch(r"[0-9a-fA-F]{%d}" % n, t[j + 2:j + 2 + n]):
                    out.append(chr(int(t[j + 2:j + 2 + n], 16)))
                    j += 2 + n
                    continue
                if re.fullmatch(r"[0-7]{3}", t[j + 1:j + 4]):
                    out.append(chr(int(t[j + 1:j + 4], 8)))
                    j += 4
                    continue
                raise self.err(f"`\\{e}` is not an escape in a string", j)
            out.append(c)
            j += 1
        raise self.err("a string is not closed", at)

    def primary(self) -> Expr:
        self.ws()
        t, at = self.text, self.i
        if at >= len(t):
            raise self.err("the query ends where an expression should be")
        c = t[at]
        if c == "(":
            self.i += 1
            e = self.binary(0)
            self.expect(")", " to close `(`")
            return Paren(e, at)
        if c == "{":
            return self.selector(None, at)
        if c in ('"', "'", "`"):
            return String(self.string(), at)
        v = self.variable()
        if v is not None:
            return v
        m = NUMBER.match(t, at)
        if m and (not t[at].isalpha() or m.group(0).lower() in ("inf", "nan")):
            self.i = m.end()
            if DURATION.match(t, at) and DURATION.match(t, at).end() > m.end():
                raise self.err("a duration stands only in a range, a step or an offset", at)
            return Number(m.group(0), at)
        w = self.word()
        if w is None:
            raise self.err(f"unexpected `{t[at:at + 12]}` where an expression should be")
        self.i += len(w)
        if w in KEYWORDS:
            raise self.err(f"`{w}` is a keyword, not an expression", at)
        if w in AGGREGATIONS and (self.peek("(") or self.word() in ("by", "without")):
            return self.aggregate(w, at)
        if self.peek("("):
            if w not in FUNCTIONS:
                raise self.err(f"`{w}` is not a PromQL function", at)
            self.expect("(")
            args = []
            while not self.eat(")"):
                args.append(self.binary(0))
                if not self.eat(","):
                    self.expect(")", f" to close `{w}(…)`")
                    break
            return Call(w, at, args)
        return self.selector(w, at)

    def aggregate(self, op: str, at: int) -> Aggregate:
        node = Aggregate(op, at, None)
        for kw in ("by", "without"):
            if self.keyword(kw):
                node.grouping, node.without = self.labels(kw), kw == "without"
        self.expect("(", f" after `{op}`")
        first = self.binary(0)
        if self.eat(","):
            node.param, node.expr = first, self.binary(0)
        else:
            node.expr = first
        self.expect(")", f" to close `{op}(…)`")
        if op in PARAMETERISED and node.param is None:
            raise self.err(f"`{op}` takes a parameter before its expression", at)
        if op not in PARAMETERISED and node.param is not None:
            raise self.err(f"`{op}` takes one expression", at)
        if node.grouping is None:
            for kw in ("by", "without"):
                if self.keyword(kw):
                    node.grouping, node.without = self.labels(kw), kw == "without"
        return node

    def selector(self, name: Optional[str], at: int) -> Selector:
        s = Selector(name, at)
        if self.peek("{"):
            self.i += 1
            while not self.eat("}"):
                self.ws()
                lat = self.i
                if self.text.startswith(('"', "'"), self.i):
                    label = self.string()
                    if self.peek(",") or self.peek("}"):
                        if s.name is not None:
                            raise self.err("a selector names its metric once", lat)
                        s.name = label
                        if not self.eat(","):
                            self.expect("}", " to close the selector")
                            break
                        continue
                else:
                    m = LABEL.match(self.text, self.i)
                    if not m:
                        if self.text.startswith("$", self.i) or self.text.startswith("[[", self.i):
                            raise self.err("a Grafana variable in place of a label name cannot be checked: name the label", lat)
                        raise self.err("expected a label name in the selector", lat)
                    self.i = m.end()
                    label = m.group(0)
                self.ws()
                op = next((o for o in ("=~", "!~", "!=", "=") if self.text.startswith(o, self.i)), None)
                if op is None:
                    raise self.err("expected `=`, `!=`, `=~` or `!~` after the label name")
                self.i += len(op)
                self.ws()
                vat = self.i
                if not self.text.startswith(('"', "'", "`"), self.i):
                    raise self.err("a label's value is a quoted string", vat)
                s.matchers.append(Matcher(label, op, self.string(), lat, vat))
                if not self.eat(","):
                    self.expect("}", " to close the selector")
                    break
        if s.name is None and not any(m.op in ("=", "=~") and m.label == "__name__" for m in s.matchers) and not s.matchers:
            raise self.err("a selector names a metric or at least one label", at)
        return s


def parse(text: str) -> Expr:
    """The query's expression; PromQLError, with the offset where reading stopped, for anything it cannot read."""
    return Parser(text).query()


@dataclass
class VariableQuery:
    kind: str                       # label_values, label_names, metrics, query_result
    offset: int
    selector: Optional[Expr] = None
    label: Optional[Tuple[str, int]] = None
    expr: Optional[Expr] = None


def variable_query(text: str) -> VariableQuery:
    """A Grafana Prometheus variable's query: `label_values(label)`, `label_values(selector, label)`,
    `label_names()` or `label_names(selector)`, `metrics(regex)` or `query_result(expr)`."""
    p = Parser(text)
    p.ws()
    at = p.i
    w = p.word()
    if w not in ("label_values", "label_names", "metrics", "query_result") or not text[p.i + len(w):].lstrip().startswith("("):
        raise PromQLError("a variable's query is label_values(…), label_names(…), metrics(…) or query_result(…)", at)
    p.i += len(w)
    p.expect("(")
    q = VariableQuery(w, at)
    if w == "query_result":
        q.expr = p.binary(0)
    elif w == "metrics":
        p.ws()
        start = p.i
        depth = 0
        while p.i < len(text) and not (text[p.i] == ")" and depth == 0):
            depth += {"(": 1, ")": -1}.get(text[p.i], 0)
            p.i += 1
        q.label = (text[start:p.i].strip(), start)
    elif w == "label_names":
        if not p.peek(")"):
            q.selector = p.binary(0)
    else:
        p.ws()
        m = LABEL.match(text, p.i)
        save = p.i
        if m and text[m.end():].lstrip().startswith(")"):
            p.i = m.end()
            q.label = (m.group(0), save)
        else:
            q.selector = p.binary(0)
            p.expect(",", " between the selector and the label")
            p.ws()
            m = LABEL.match(text, p.i)
            if not m:
                raise p.err("expected the label whose values are listed")
            q.label = (m.group(0), p.i)
            p.i = m.end()
    p.expect(")", f" to close `{w}(…)`")
    p.ws()
    if p.i < len(text):
        raise p.err(f"unexpected `{text[p.i:p.i + 12]}` after the variable's query")
    return q


def variables(text: str) -> List[Tuple[str, int, int]]:
    """Each Grafana variable in a string: (name, start, end)."""
    return [(m.group(1) or m.group(2) or m.group(3), m.start(), m.end()) for m in VARIABLE.finditer(text)]
