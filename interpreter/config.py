"""`Config.load` (Platform 10.1; v0.3 R8, X-905): the loader core every backend shares, as fortis-runtime's
`config.rs` implements it for the VM and native code, byte for byte; tests/cases/config/loader.json is the arbiter.

`load(schema, inputs)` reads the layers, lowest to highest: field initialisers, `config/base.yaml`,
`config/<stage>.yaml`, `.env` (development and test only), the `APP__` environment variables and the arguments.
It returns `{"value": tree}`, the leaves some layer set (converted) and the sections it visited, or
`{"failure": {"code", "key", "source", "reason"}}` for the first failure, which never carries a value's text.

A schema is `{"fields": [field]}`; a field is `{"name", "type": "bool" | "int" | "string" | "secret" | "section",
"optional", "default", "lo", "hi", "fields"}` (int bounds always numbers, string bounds the scalar refinement or
null, `fields` for a section). Inputs are `{"environment": {name: text}, "files": {path: text or None (not UTF-8)},
"dotenv_world_readable": bool, "args": [text]}`; a path absent from `files` does not exist."""
from __future__ import annotations

import re
from typing import Any, Dict, List, Optional, Tuple

CREDENTIAL_WORDS = {"password", "secret", "token", "key", "credential", "dsn"}
STAGE = re.compile(r"[a-z][a-z0-9_-]*")


def world_readable(path: str, root: str) -> bool:
    """Whether every user of the host can read the file at `path`, below the file system's `root` (POSIX; X-943,
    D-1058): the file has the world-read bit and every directory from `root` down to it the world-search bit, so a
    `.env` inside a root that only its owner can enter, as a test's file system is, is not. fortis-runtime's
    `config::world_readable` is the same rule."""
    import os
    if os.name != "posix":
        return False
    try:
        if not os.stat(path).st_mode & 0o004:
            return False
        top = os.path.realpath(root)
        d = os.path.dirname(os.path.realpath(path))
        while True:
            if not os.stat(d).st_mode & 0o001:
                return False
            parent = os.path.dirname(d)
            if d == top or parent == d:
                return True
            d = parent
    except OSError:
        return False
INT = re.compile(r"-?[0-9]+")
KEY = re.compile(r"[A-Za-z0-9_-]+")
NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
USERINFO = re.compile(r"[A-Za-z][A-Za-z0-9+.-]*://[^/?#@ \t\r\n\f\v]*@")   # searched for anywhere in a value (X-953)
PLAIN_BAD = tuple("[]{}&*!|>%@`")


class Fail(Exception):
    def __init__(self, code: str, key: str, source: str, reason: str):
        super().__init__(reason)
        self.failure = {"code": code, "key": key, "source": source, "reason": reason}


def snake(name: str) -> str:
    """`poolSize` -> `pool_size`: an underscore before each capital that follows a lower-case letter or a digit."""
    out = []
    for i, c in enumerate(name):
        if "A" <= c <= "Z" and i > 0 and ("a" <= name[i - 1] <= "z" or "0" <= name[i - 1] <= "9"):
            out.append("_")
        out.append(c.lower() if "A" <= c <= "Z" else c)
    return "".join(out)


def words(name: str) -> List[str]:
    """A field name's words: split on case changes and underscores (the credential check, Platform 10.1)."""
    return [w for w in snake(name).split("_") if w]


class Node:
    """A schema field with its three spellings."""
    def __init__(self, f: Dict[str, Any], path: List[str]):
        self.f, self.path = f, path + [f["name"]]
        self.dotted = ".".join(self.path)
        self.file = ".".join(snake(p) for p in self.path)
        self.env = "APP__" + "__".join(snake(p).upper() for p in self.path)
        self.flag = "--" + ".".join(snake(p).replace("_", "-") for p in self.path)
        self.section = f["type"] == "section"
        self.children = [Node(c, self.path) for c in f.get("fields", [])] if self.section else []


def walk(nodes: List[Node]):
    for n in nodes:
        yield n
        yield from walk(n.children)


# ---------------------------------------------------------------- sources
def yaml_entries(text: str, source: str) -> List[Tuple[List[str], Optional[Tuple[bool, str]], bool, int]]:
    """The YAML subset of Platform 10.1 as amended (X-905): nested `key: value` mappings only. Each entry is
    (key path as written, scalar (quoted, text) or None for null, whether it opens a mapping, line)."""
    def syntax(n):
        return Fail("config.syntax", "", source, f"line {n} is not a supported `key: value` line")

    lines = []
    for n, raw in enumerate(text.split("\n"), 1):
        if raw.endswith("\r"):
            raw = raw[:-1]
        stripped = raw.lstrip(" \t")
        if "\t" in raw[:len(raw) - len(stripped)]:
            raise syntax(n)
        if stripped == "" or stripped.startswith("#"):
            continue
        m = re.match(r"([A-Za-z0-9_-]+):(.*)$", stripped)
        if m is None:
            raise syntax(n)
        lines.append((n, len(raw) - len(stripped), m.group(1), m.group(2)))
    out = []
    stack: List[Tuple[int, List[str]]] = []      # (indent of the mapping's lines, its key path)
    seen: Dict[Tuple[str, ...], set] = {}
    opener: Optional[Tuple[int, List[str]]] = None   # the previous line was `key:` with no value
    for idx, (n, indent, key, rest) in enumerate(lines):
        if not stack:
            if indent != 0:
                raise syntax(n)
            stack.append((0, []))
        elif opener is not None and indent > stack[-1][0]:
            stack.append((indent, opener[1]))
        else:
            while stack and stack[-1][0] > indent:
                stack.pop()
            if not stack or stack[-1][0] != indent:
                raise syntax(n)
        opener = None
        path = stack[-1][1] + [key]
        keys = seen.setdefault(tuple(stack[-1][1]), set())
        if key in keys:
            raise Fail("config.duplicate", ".".join(path), source, "is set twice")
        keys.add(key)
        if rest != "" and not rest.startswith(" "):
            raise syntax(n)
        value = rest.lstrip(" ")
        if value == "" or value.startswith("#"):
            # `key:` alone opens a mapping when the next line is deeper; otherwise it is null
            if idx + 1 < len(lines) and lines[idx + 1][1] > indent:
                opener = (indent, path)
                out.append((path, None, True, n))
            else:
                out.append((path, None, False, n))
            continue
        out.append((path, scalar(value, n, syntax), False, n))
    return out


def scalar(value: str, n: int, syntax) -> Optional[Tuple[bool, str]]:
    """One value after `key: ` (comments included): (quoted, text), or None for null."""
    for q in ('"', "'"):
        if not value.startswith(q):
            continue
        out, i = [], 1
        while i < len(value):
            c = value[i]
            if q == '"' and c == "\\":
                if i + 1 >= len(value) or value[i + 1] not in '\\"nt':
                    raise syntax(n)
                out.append({"\\": "\\", '"': '"', "n": "\n", "t": "\t"}[value[i + 1]])
                i += 2
                continue
            if c == q:
                if q == "'" and value[i + 1:i + 2] == "'":
                    out.append("'")
                    i += 2
                    continue
                if not re.fullmatch(r"( +(#.*)?)?", value[i + 1:]):
                    raise syntax(n)
                return True, "".join(out)
            out.append(c)
            i += 1
        raise syntax(n)
    cut = value.find(" #")
    plain = (value if cut < 0 else value[:cut]).rstrip(" ")
    if plain.startswith(PLAIN_BAD) or plain.startswith("- ") or plain == "-":
        raise syntax(n)
    if plain in ("null", "~"):
        return None
    return False, plain


def dotenv_entries(text: str) -> List[Tuple[str, str]]:
    out, seen = [], set()
    for n, raw in enumerate(text.split("\n"), 1):
        if raw.endswith("\r"):
            raw = raw[:-1]
        line = raw.lstrip(" ")
        if line.strip(" ") == "" or line.startswith("#"):
            continue
        name, eq, value = line.partition("=")
        if not eq or not NAME.fullmatch(name):
            raise Fail("config.syntax", "", ".env", f"line {n} is not `NAME=value`")
        if name in seen:
            raise Fail("config.duplicate", name, ".env", "is set twice")
        seen.add(name)
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        out.append((name, value))
    return out


def argument_entries(args: List[str]) -> List[Tuple[str, str]]:
    out, seen, i = [], set(), 0
    while i < len(args):
        a = args[i]
        bad = Fail("config.syntax", "", "arguments", f"argument {i + 1} is not `--key=value` or `--key value`")
        if not a.startswith("--") or len(a) == 2:
            raise bad
        if "=" in a:
            k, _, v = a[2:].partition("=")
            if k == "":
                raise bad
            i += 1
        else:
            if i + 1 >= len(args) or args[i + 1].startswith("--"):
                raise bad
            k, v = a[2:], args[i + 1]
            i += 2
        if k in seen:
            raise Fail("config.duplicate", "--" + k, "arguments", "is set twice")
        seen.add(k)
        out.append(("--" + k, v))
    return out


# ---------------------------------------------------------------- the loader
def load(schema: Dict[str, Any], inputs: Dict[str, Any]) -> Dict[str, Any]:
    try:
        return {"value": _load(schema, inputs)}
    except Fail as f:
        return {"failure": f.failure}


def _load(schema, inputs):
    roots = [Node(f, []) for f in schema["fields"]]
    nodes = list(walk(roots))
    by_file: Dict[str, Node] = {}
    by_env: Dict[str, Node] = {}
    by_flag: Dict[str, Node] = {}
    for n in nodes:                                   # two fields one spelling names: the first (as config.rs)
        by_file.setdefault(n.file, n)
        by_env.setdefault(n.env, n)
        by_flag.setdefault(n.flag, n)
    environment: Dict[str, str] = inputs.get("environment", {})
    files: Dict[str, Optional[str]] = inputs.get("files", {})
    stage = environment.get("FORTIS_STAGE", "development")
    if not STAGE.fullmatch(stage):
        raise Fail("config.invalid", "FORTIS_STAGE", "environment", "is not a stage name")
    values: Dict[str, Tuple[bool, str, str]] = {}     # dotted path -> (quoted, text, source)

    def assign(n: Node, scalar_: Optional[Tuple[bool, str]], source: str, mapping: bool = False):
        if n.section and not mapping:
            raise Fail("config.invalid", n.dotted, source, "is a section, not a value")
        if not n.section and mapping:
            raise Fail("config.invalid", n.dotted, source, "is a value, not a section")
        if n.section or scalar_ is None:
            return
        if n.f["type"] == "secret" and source.endswith(".yaml"):
            raise Fail("config.secret_source", n.dotted, source, "is a secret and cannot be set in a configuration file")
        if n.f["type"] == "secret" and source == "arguments":
            raise Fail("config.secret_source", n.dotted, source, "is a secret and cannot be set on the command line")
        values[n.dotted] = (scalar_[0], scalar_[1], source)

    for path in ("config/base.yaml", f"config/{stage}.yaml"):
        if path not in files:
            continue
        text = files[path]
        if text is None:
            raise Fail("config.syntax", "", path, "cannot be read as UTF-8 text")
        for keys, sc, opens, _ in yaml_entries(text, path):
            n = by_file.get(".".join(keys))
            if n is None:
                raise Fail("config.unknown_key", ".".join(keys), path, "names no configuration field")
            if opens:
                assign(n, None, path, mapping=True)
            elif sc is None and n.section:
                continue                                   # `limits:` with nothing below, or null: unset
            else:
                assign(n, sc, path)
    if ".env" in files:
        if stage not in ("development", "test"):
            raise Fail("config.env_file", "", ".env", f"is present in stage {stage}; `.env` is read only in development and test")
        if inputs.get("dotenv_world_readable", False):
            raise Fail("config.env_file", "", ".env", "is readable by every user")
        text = files[".env"]
        if text is None:
            raise Fail("config.syntax", "", ".env", "cannot be read as UTF-8 text")
        for name, value in dotenv_entries(text):
            if name.startswith("APP__"):
                resolve_env(by_env, name, value, ".env", assign)
    for name in sorted(k for k in environment if k.startswith("APP__")):
        resolve_env(by_env, name, environment[name], "environment", assign)
    for flag, value in argument_entries(list(inputs.get("args", []))):
        n = by_flag.get(flag)
        if n is None:
            raise Fail("config.unknown_key", flag, "arguments", "names no configuration field")
        assign(n, (False, value), "arguments")
    return build(roots, values)


def resolve_env(by_env, name, value, source, assign):
    n = by_env.get(name)
    if n is None:
        raise Fail("config.unknown_key", name, source, "names no configuration field")
    assign(n, (False, value), source)


# ---------------------------------------------------------------- one key, read-only (X-1412)
def resolve(schema: Dict[str, Any], inputs: Dict[str, Any], path: List[str]) -> Dict[str, Any]:
    """The value `load` gives one leaf, the field at `path` (`["port"]`), and the layer that set it, read through
    `load`'s layers in its order with its parsing; `fortis metrics` finds a service's port and address with it
    (Platform 6.8; X-1412, for review). It ignores every other key: another field's value is never converted, kept
    or returned, so an unknown key, a missing secret or another field's bad value cannot stop it.

    Returns `{"value": v, "source": layer}`, layer being `config/base.yaml`, `config/<stage>.yaml`, `.env`,
    `environment` or `arguments`; `{"value": None, "source": "initialiser"}` when no layer sets it and the field has an
    initialiser (whose value the caller knows); `{"value": None, "source": None}` for an optional field no layer sets;
    or `{"failure": …}` as `load` gives it, for this field or for what stops every key: a stage that is no stage's
    name, a `.env` outside development and test or readable by every user, a layer that does not parse."""
    try:
        return _resolve(schema, inputs, path)
    except Fail as f:
        return {"failure": f.failure}


def _resolve(schema, inputs, path):
    roots = [Node(f, []) for f in schema["fields"]]
    nodes = list(walk(roots))
    target = next((n for n in nodes if n.path == list(path)), None)
    if target is None or target.section:
        raise ValueError(f"{'.'.join(path)} is not a leaf of the schema")
    by_file: Dict[str, Node] = {}
    by_env: Dict[str, Node] = {}
    by_flag: Dict[str, Node] = {}
    for n in nodes:                                   # two fields one spelling names: the first, as load
        by_file.setdefault(n.file, n)
        by_env.setdefault(n.env, n)
        by_flag.setdefault(n.flag, n)
    mine = {id(target)} | {id(n) for n in nodes if n.section and target.path[:len(n.path)] == n.path}
    environment: Dict[str, str] = inputs.get("environment", {})
    files: Dict[str, Optional[str]] = inputs.get("files", {})
    stage = environment.get("FORTIS_STAGE", "development")
    if not STAGE.fullmatch(stage):
        raise Fail("config.invalid", "FORTIS_STAGE", "environment", "is not a stage name")
    found: List[Tuple[bool, str, str]] = []

    def assign(n: Optional[Node], scalar_: Optional[Tuple[bool, str]], source: str, mapping: bool = False):
        if n is None or id(n) not in mine:
            return                                     # another key: never read
        if n.section and not mapping:
            raise Fail("config.invalid", n.dotted, source, "is a section, not a value")
        if not n.section and mapping:
            raise Fail("config.invalid", n.dotted, source, "is a value, not a section")
        if n.section or scalar_ is None:
            return
        if n.f["type"] == "secret" and source.endswith(".yaml"):
            raise Fail("config.secret_source", n.dotted, source, "is a secret and cannot be set in a configuration file")
        if n.f["type"] == "secret" and source == "arguments":
            raise Fail("config.secret_source", n.dotted, source, "is a secret and cannot be set on the command line")
        found[:] = [(scalar_[0], scalar_[1], source)]

    for layer in ("config/base.yaml", f"config/{stage}.yaml"):
        if layer not in files:
            continue
        text = files[layer]
        if text is None:
            raise Fail("config.syntax", "", layer, "cannot be read as UTF-8 text")
        for keys, sc, opens, _ in yaml_entries(text, layer):
            n = by_file.get(".".join(keys))
            if opens:
                assign(n, None, layer, mapping=True)
            elif not (sc is None and n is not None and n.section):
                assign(n, sc, layer)
    if ".env" in files:
        if stage not in ("development", "test"):
            raise Fail("config.env_file", "", ".env", f"is present in stage {stage}; `.env` is read only in development and test")
        if inputs.get("dotenv_world_readable", False):
            raise Fail("config.env_file", "", ".env", "is readable by every user")
        text = files[".env"]
        if text is None:
            raise Fail("config.syntax", "", ".env", "cannot be read as UTF-8 text")
        for name, value in dotenv_entries(text):
            if name == target.env:
                assign(by_env.get(name), (False, value), ".env")
    if target.env in environment:
        assign(by_env.get(target.env), (False, environment[target.env]), "environment")
    for flag, value in argument_entries(list(inputs.get("args", []))):
        if flag == target.flag:
            assign(by_flag.get(flag), (False, value), "arguments")
    if found:
        quoted, text, source = found[0]
        return {"value": convert(target, quoted, text, source), "source": source}
    if target.f["default"]:
        return {"value": None, "source": "initialiser"}
    if target.f["optional"]:
        return {"value": None, "source": None}
    raise Fail("config.missing", target.dotted, "", "is required and no layer sets it")


def credential(n: Node) -> bool:
    return any(w.lower() in CREDENTIAL_WORDS for w in words(n.f["name"]))


def initialised_credential(nodes: List[Node]) -> None:
    """A section no layer reached takes the initialiser of the field that holds it: a credential-named string leaf
    below that holds text there (one that is not optional, or has an initialiser of its own) is a credential an
    initialiser supplies (X-953)."""
    for n in nodes:
        if n.section:
            initialised_credential(n.children)
        elif n.f["type"] == "string" and credential(n) and (n.f["default"] or not n.f["optional"]):
            raise Fail("config.credential", n.dotted, "initialiser", "carries a credential but is not a Secret")


def build(nodes: List[Node], values) -> Dict[str, Any]:
    out: Dict[str, Any] = {}
    for n in nodes:
        if n.section:
            touched = any(m.dotted in values for m in walk(n.children))
            if touched or not n.f["default"]:
                out[n.f["name"]] = build(n.children, values)
            else:
                initialised_credential(n.children)
            continue
        if n.dotted in values:
            out[n.f["name"]] = convert(n, *values[n.dotted])
        elif n.f["default"] and n.f["type"] == "string" and credential(n):
            # an initialiser's text is a value too: a credential-named field takes it only as a Secret (X-953)
            raise Fail("config.credential", n.dotted, "initialiser", "carries a credential but is not a Secret")
        elif not n.f["default"] and not n.f["optional"]:
            raise Fail("config.missing", n.dotted, "", "is required and no layer sets it")
    return out


def initialised(schema: List[Dict[str, Any]], tree: Dict[str, Any], value, path: List[str]) -> None:
    """The string fields of the built configuration `value` no layer set (absent from the loader's `tree`), whose
    text an initialiser gave: userinfo there fails the load as `config.credential`, layer `initialiser` (X-953,
    D-1142), in declaration order, as fortis-runtime's `initialised_text` is applied by the VM and native code."""
    for row in schema:
        f = row["name"]
        here = path + [f]
        v = getattr(value, "fields", {}).get(f)
        if row["type"] == "section":
            sub = tree.get(f)
            initialised(row["fields"], sub if isinstance(sub, dict) else {}, v, here)
        elif row["type"] == "string" and f not in tree and isinstance(v, str) and USERINFO.search(v):
            raise Fail("config.credential", ".".join(here), "initialiser", "carries a credential but is not a Secret")


def bounds(lo, hi) -> str:
    return f"{'' if lo is None else lo}..{'' if hi is None else hi}"


def convert(n: Node, quoted: bool, text: str, source: str):
    t, f = n.f["type"], n.f
    if t == "int":
        if quoted or not INT.fullmatch(text):
            raise Fail("config.invalid", n.dotted, source, "is not an integer")
        digits = text.lstrip("-").lstrip("0")
        if len(digits) > 39:                             # past every bound (an i128 has 39 digits), and past the
            raise Fail("config.invalid", n.dotted, source, f"is outside {bounds(f['lo'], f['hi'])}")   # int() limit
        v = int(("-" if text.startswith("-") else "") + (digits or "0"))
        if (f["lo"] is not None and v < f["lo"]) or (f["hi"] is not None and v > f["hi"]):
            raise Fail("config.invalid", n.dotted, source, f"is outside {bounds(f['lo'], f['hi'])}")
        return v
    if t == "bool":
        if quoted or text not in ("true", "false"):
            raise Fail("config.invalid", n.dotted, source, "is not true or false")
        return text == "true"
    if t == "string":
        count = len(text)
        if (f.get("lo") is not None and count < f["lo"]) or (f.get("hi") is not None and count > f["hi"]):
            raise Fail("config.invalid", n.dotted, source, f"must have {bounds(f.get('lo'), f.get('hi'))} scalars")
        if credential(n) or USERINFO.search(text):
            raise Fail("config.credential", n.dotted, source, "carries a credential but is not a Secret")
        return text
    return text                                            # a secret: its text, wrapped by the backend
