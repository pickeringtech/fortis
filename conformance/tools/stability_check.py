"""The stability promise's check against the release's baseline (Language Reference 4.8; X-1329).

    python3 -I conformance/tools/stability_check.py [--json]   compare the tree with the baseline; write nothing
    python3 -I conformance/tools/stability_check.py --write    write the baseline (refused once the release is tagged)

LR 4.8 says each promise is kept by a check that exists. This is the check: the baseline in conformance/stability/
holds, for the release it names, what that release promises to keep, and the gate's `stability` step refuses any
removal or change of it, and allows additions, and a declaration's failure set narrowed as LR 4.4's compatible change 2
allows: a `fails` bound written where there was none, or a set that names fewer failures (X-1401):

- **surface.json**, the exported interface of each core module (library/fortis, LR 15) and of each kit's signature
  module (reference/library/kits): every exported declaration and every member of an exported type, private ones
  included, as LR 4.4 defines the surface `fortis diff` judges, each with its head (signature and modifiers), its
  visibility, its failures, contracts and aspects, from `fortisc view --decls --json` (the model the library
  reference is rendered from: `fortis diff` cannot read a core module, whose `trusted` declarations check only as the
  standard package, X-1329); and what the view does not show, read from the declaration's text: an enum's variants, a
  class's fields with their initialisers and visibility, every constant and conversion of a type with its visibility
  (a constant whole, a conversion's head), an error's code and payload, and a mixin or an aspect whole (LR 4.4
  compares those whole) (X-1341). The view runs with this tree as its toolchain root and no other FORTIS_ setting, so
  the surface is the same in every environment, and a standard module read as a single program is refused. Each kit
  carries its version in library/fortis/compatibility.yaml: a kit follows semantic versioning within its
  compatibility set (Platform Specification 1.3), so a change to a kit's surface is refused unless the kit's major
  version moved up to a strictly greater integer; a version deleted, unreadable or lowered is itself a change
  (X-1341).
- **codes.json**, every diagnostic code of docs/agent/codes.md with its class and the rules its row names: a code
  is never removed, never moves class, and never loses a rule.
- **schemas.json**, each record schema of reference/schemas/ as the property paths it states, each with its type,
  constant, pattern, format, numeric and length bounds, enumerated values and required fields, and
  fortis.project/v1's keys as both manifest readers hold them: a path is never removed, a type, constant, pattern,
  format or bound never added, removed or changed (X-1341), an enumeration never added and a value never dropped
  from one, and a required field never made optional (fields and values may be added); a manifest key is never
  removed from either reader.
- **corpus.json**, the compatibility suite: every conformance program and package with its verdict and a digest of
  its expectation (its declared codes and expected output, not its line numbers): a fixture is never removed, and
  its verdict and expectation never change. LR 4.8's promise is about programs; a fixture's text may change while
  it keeps its expectation.

An exception the promise allows (a soundness fix refusing a program the Language Reference always rejected, a
preview, a kit's major version) is listed in exceptions.json with its register ID and reason; the check reports it
and passes. `--write` writes the baseline from the tree: the integrator writes it at the release's cut, and once the
release's tag (`v1.0.0`) exists the baseline is frozen: `--write` refuses, and the check refuses a baseline that
differs from the tag's. Exit 0 when nothing promised is removed or changed, 1 otherwise, 2 for an invalid
invocation.
"""
import hashlib
import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
sys.path.insert(0, HERE)
import hostcmd  # noqa: E402
FORTISC = hostcmd.executable(os.path.join(ROOT, "compiler", "target", "release", "fortisc"))  # fortisc.exe on Windows (D-2218)
RELEASE = "v1.0"                    # the release whose promise the baseline holds
TAG = "v1.0.0"                      # once this tag exists, the baseline is frozen
BASELINE = os.path.join(ROOT, "conformance", "stability", RELEASE)
PARTS = ("surface", "codes", "schemas", "corpus")
CORE = os.path.join(ROOT, "library", "fortis")
KITS = os.path.join(ROOT, "reference", "library", "kits")
SCHEMAS = os.path.join(ROOT, "reference", "schemas")
CODES = os.path.join(ROOT, "docs", "agent", "codes.md")
COMPAT = os.path.join(CORE, "compatibility.yaml")
PROJECT_RS = os.path.join(ROOT, "compiler", "crates", "fortis-names", "src", "project.rs")
OUT = os.path.join(ROOT, "build", "stability.json")
WHOLE = ("aspect", "mixin")         # compared whole (LR 4.4)


def digest(text, n=16):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()[:n]


def norm(text):
    return " ".join(str(text or "").split())


# ------------------------------------------------------------------ the surface

def strip_comment(line):
    """A source line without its `//` comment (a `//` inside a string literal is kept)."""
    out, quoted, i = [], False, 0
    while i < len(line):
        c = line[i]
        if quoted:
            out.append(c)
            if c == "\\" and i + 1 < len(line):
                out.append(line[i + 1])
                i += 1
            elif c == '"':
                quoted = False
        elif c == '"':
            quoted = True
            out.append(c)
        elif line.startswith("//", i):
            break
        else:
            out.append(c)
        i += 1
    return "".join(out).rstrip()


def declaration_text(lines, line):
    """The lines of the declaration that starts at `line` (1-based), each with the depth of braces it starts at, and
    comments removed: to the brace that closes its body, or its one line when it has none."""
    out, depth, opened = [], 0, False
    for text in lines[line - 1:]:
        code = strip_comment(text)
        out.append((depth, code))
        quoted = False
        for i, c in enumerate(code):
            if quoted:
                if c == '"' and code[i - 1] != "\\":
                    quoted = False
            elif c == '"':
                quoted = True
            elif c == "{":
                depth, opened = depth + 1, True
            elif c == "}":
                depth -= 1
        if not opened or depth <= 0:
            break
    return out


def split_top(text, sep=","):
    parts, depth, cur = [], 0, []
    for c in text:
        if c in "([{<":
            depth += 1
        elif c in ")]}>":
            depth -= 1
        if c == sep and depth == 0:
            parts.append("".join(cur))
            cur = []
        else:
            cur.append(c)
    parts.append("".join(cur))
    return [norm(p) for p in parts if norm(p)]


# a field (`name: Type`, exported or not, with its initialiser) and an enum's variant line (capitalised): a method's
# head never matches either, since a modifier or `func` stands before its name
FIELD = re.compile(r"^(?:export\s+)?([a-z_]\w*)\s*:\s*\S")
VARIANT = re.compile(r"^[A-Z]")


def members(kind, lines, line):
    """What a declaration's head does not show (LR 4.4): an enum's variants, a class's fields, an error's code and
    payload, and a mixin or an aspect whole."""
    text = declaration_text(lines, line)
    body = [code.strip() for depth, code in text[1:] if depth == 1 and code.strip() and code.strip() != "}"]
    if kind in WHOLE:
        return {"whole": digest(" ".join(norm(code) for _, code in text))}
    if kind == "enum":
        variants = [v for b in body if VARIANT.match(b) for v in split_top(b.rstrip("}"))]
        return {"variants": variants}
    if kind == "class":
        return {"fields": [norm(b) for b in body if FIELD.match(b)]}
    if kind == "error":
        inner = " ".join(norm(code) for depth, code in text[1:] if depth >= 1)
        kept = re.sub(r'\bmessage:\s*"(?:[^"\\]|\\.)*"', "", inner)
        return {"error": norm(kept.rstrip("}"))}
    return {}


def head_params(head):
    """(before, parameters, after) of a declaration's head: the text before its parameter list, the parameters, each
    normalised, and the text after the list's closing parenthesis."""
    start = head.find("(")
    if start < 0:
        return head, [], ""
    depth = 0
    for i in range(start, len(head)):
        depth += 1 if head[i] in "([{<" else -1 if head[i] in ")]}>" else 0
        if depth == 0:
            return head[:start], split_top(head[start + 1:i]), head[i + 1:]
    return head, [], ""


# a member a declaration's body states that `fortisc view --decls` does not report (X-1341): a constant and a
# conversion, each with its visibility
CONST = re.compile(r"^(?:export\s+)?const\s+([A-Za-z_]\w*)")
CONVERT = re.compile(r"^(?:export\s+)?(?:(?:pure|try|noalloc|async)\s+)*convert\s+(to|from)\s+([^\s(]+)")


def statement(body, i):
    """The member statement that starts at body[i], joined with the lines that continue it until its brackets close."""
    text, depth, j = "", 0, i
    while j < len(body):
        text = (text + " " + body[j]).strip()
        for c in body[j]:
            depth += c in "([" and 1 or (c in ")]" and -1 or 0)
        if depth <= 0:
            break
        j += 1
    return norm(text)


def head_of(text):
    """A conversion's head: its text before the body (`=>` or the brace that opens it)."""
    depth = 0
    for i, c in enumerate(text):
        if c in "([":
            depth += 1
        elif c in ")]":
            depth -= 1
        elif depth == 0 and (c == "{" or text.startswith("=>", i)):
            return norm(text[:i])
    return norm(text)


def text_members(lines, line):
    """(key, entry) for each constant and conversion the declaration at `line` states in its body, private ones
    included (LR 4.4): a constant's whole statement (its type and value are what a user folds), a conversion's head,
    each with whether it is exported (X-1341)."""
    text = declaration_text(lines, line)
    body = [code.strip() for depth, code in text[1:] if depth == 1 and code.strip() and code.strip() != "}"]
    out = []
    for i, b in enumerate(body):
        m = CONST.match(b)
        if m:
            out.append((m.group(1), {"kind": "const", "head": statement(body, i), "exported": b.startswith("export ")}))
            continue
        m = CONVERT.match(b)
        if m:
            out.append((f"convert {m.group(1)} {m.group(2)}", {"kind": "conversion", "head": head_of(statement(body, i)), "exported": b.startswith("export ")}))
    return out


def view_env():
    """The environment `fortisc view` reads the library in: the toolchain root is this tree, canonical, and no other
    FORTIS_ setting of the caller's reaches it, so the surface is the same wherever the check runs (X-1341). A root
    the module is not under made the toolchain read a core module as a single program, and qualify its failures'
    identities (`CurrencyMismatch@<single>/main`)."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("FORTIS_")}
    env["FORTIS_ROOT"] = os.path.realpath(ROOT)
    return env


def shown(path):
    """A file of the checkout as git, the tools and this check's messages name it: relative to the checkout, written
    with `/` on every host (D-2200); one on another drive than the checkout (Windows) by its absolute path."""
    try:
        path = os.path.relpath(path, ROOT)
    except ValueError:
        pass
    return path.replace(os.sep, "/")


def view(path):
    """`fortisc view --decls --json` of one module file: its declaration records."""
    r = subprocess.run([FORTISC, "view", "--decls", "--json", shown(path)], capture_output=True, text=True, cwd=ROOT, timeout=300,
                       env=view_env(), encoding="utf-8")
    if r.returncode != 0:
        raise RuntimeError(f"fortisc view {shown(path)} exited {r.returncode}: {(r.stderr or r.stdout).strip()[-200:]}")
    return [json.loads(l) for l in r.stdout.splitlines() if l.startswith("{")]


def module_surface(path, decls=None):
    """One module's surface: key -> entry, keyed `Type.member` or `name`, each entry the declaration's kind, head,
    failures, contracts, aspects and members."""
    decls = view(path) if decls is None else decls
    with open(path, encoding="utf-8") as fh:
        lines = fh.read().split("\n")
    top = {d["name"]: d for d in decls if d.get("member_of") is None}
    out = {}
    for d in decls:
        parent = top.get(d.get("member_of")) if d.get("member_of") else None
        # an exported declaration, or any member of an exported type (LR 4.4: private ones included)
        if not (d.get("exported") if parent is None else parent.get("exported")):
            continue
        key = f"{d['member_of']}.{d['name']}" if d.get("member_of") else d["name"]
        # a standard module's failures are named as the standard package names them: an identity qualified as a
        # single program's means the toolchain did not read the module as the library (X-1341)
        single = [i for i in (d.get("failures") or {}).get("identities", []) if "@<single>/" in str(i)]
        if single:
            raise RuntimeError(f"fortisc view read {shown(path)} as a single program, not the standard package ({single[0]}): "
                               "its toolchain root is not this tree")
        entry = {"kind": d.get("declaration"), "head": norm(d.get("head")), "exported": bool(d.get("exported")), "failures": d.get("failures"),
                 "contracts": d.get("contracts") or [], "aspects": d.get("aspects") or []}
        if parent is None:
            entry.update(members(d.get("declaration"), lines, d["line"]))
            for name, member in text_members(lines, d["line"]):
                out[f"{d['name']}.{name}"] = member
        if key in out:                                  # never expected; kept apart rather than lost
            key = f"{key}@{d['line']}"
        out[key] = entry
    return out


def kit_versions():
    """Each standard package's version in the compatibility set (library/fortis/compatibility.yaml)."""
    out, inside = {}, False
    with open(COMPAT, encoding="utf-8") as fh:
        for line in fh:
            if re.match(r"^packages:\s*$", line):
                inside = True
                continue
            if inside:
                m = re.match(r'^\s+([\w.]+):\s*"?([\w.]+)"?', line)
                if not m:
                    if line.strip() and not line.startswith(" "):
                        inside = False
                    continue
                out[m.group(1)] = m.group(2)
    return out


def kit_of(module, versions):
    """The standard package a kit signature module belongs to: the longest package name it starts with."""
    best = max((p for p in versions if module == p or module.startswith(p + ".")), key=len, default="fortis")
    return best


def surface():
    """Flat, one entry per line in the baseline: `MODULE` -> its package and version, `MODULE KEY` -> a declaration."""
    versions = kit_versions()
    out = {}
    files = [("fortis." + n[:-3], os.path.join(CORE, n)) for n in sorted(os.listdir(CORE)) if n.endswith(".ft")]
    files += [(n[:-3], os.path.join(KITS, n)) for n in sorted(os.listdir(KITS)) if n.endswith(".ft")]
    for module, path in files:
        kit = "fortis" if path.startswith(CORE) else kit_of(module, versions)
        out[module] = {"package": kit, "version": versions.get(kit)}
        for key, entry in module_surface(path).items():
            out[f"{module} {key}"] = entry
    return out


# ------------------------------------------------------------------ codes, schemas and manifest keys

def codes():
    """Each code of docs/agent/codes.md: its class (the section it is listed under) and the rules its row names."""
    out, klass = {}, None
    with open(CODES, encoding="utf-8") as fh:
        for line in fh:
            h = re.match(r"^## (.+?)\s*$", line)
            if h:
                klass = h.group(1)
                continue
            m = re.match(r"^\|\s*`?([EW]-[A-Z]+-\d{3})`?\s*\|([^|]*)\|", line)
            if m and m.group(1) not in out:
                out[m.group(1)] = {"class": klass, "rules": sorted(set(re.findall(r"\b(?:LANG|PLAT|PROG)-[A-Z0-9]+-\d{2}\b", m.group(2))))}
    return out


# the facts of a schema path compared whenever either side states them (X-1341): a type, constant, pattern or format,
# and every numeric bound, may never be added, removed or changed
FACTS = ("type", "const", "pattern", "format", "minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "multipleOf",
         "minLength", "maxLength", "minItems", "maxItems", "minProperties", "maxProperties", "uniqueItems")


def schema_paths(node, path="", out=None):
    """A JSON schema as the property paths it states: path -> its FACTS, enum and required."""
    out = {} if out is None else out
    if not isinstance(node, dict):
        return out
    facts = {k: node[k] for k in FACTS if k in node}
    if "enum" in node:
        facts["enum"] = sorted(node["enum"], key=json.dumps)
    if "required" in node:
        facts["required"] = sorted(node["required"])
    out[path or "/"] = facts
    for name, sub in sorted((node.get("properties") or {}).items()):
        schema_paths(sub, f"{path}/{name}", out)
    if isinstance(node.get("items"), dict):
        schema_paths(node["items"], f"{path}/[]", out)
    for k in ("if", "then", "else", "not", "additionalProperties"):
        if isinstance(node.get(k), dict):
            schema_paths(node[k], f"{path}/{k}", out)
    for k in ("allOf", "anyOf", "oneOf", "prefixItems"):
        for i, sub in enumerate(node.get(k) or []):
            # a conditional member is named by its condition, so inserting one never renames the others
            tag = json.dumps(sub["if"], sort_keys=True) if isinstance(sub, dict) and "if" in sub else str(i)
            schema_paths(sub, f"{path}/{k}[{tag}]", out)
    for k in ("$defs", "definitions"):
        for name, sub in sorted((node.get(k) or {}).items()):
            schema_paths(sub, f"{path}/{k}/{name}", out)
    return out


def manifest_keys():
    """fortis.project/v1's keys as each manifest reader holds them."""
    sys.path.insert(0, HERE)
    import project  # noqa: E402
    with open(PROJECT_RS, encoding="utf-8") as fh:
        m = re.search(r"pub const MANIFEST_KEYS: &\[&str\] = &\[([^\]]*)\]", fh.read())
    return {"conformance/tools/project.py": sorted(project.MANIFEST_KEYS),
            "compiler/crates/fortis-names/src/project.rs": sorted(re.findall(r'"([^"]+)"', m.group(1))) if m else []}


def schemas():
    """Flat, one entry per line in the baseline: `SCHEMA PATH` -> its facts, `fortis.project/v1 READER` -> its keys."""
    out = {}
    for name in sorted(os.listdir(SCHEMAS)):
        if name.endswith(".json"):
            with open(os.path.join(SCHEMAS, name), encoding="utf-8") as fh:
                for path, facts in schema_paths(json.load(fh)).items():
                    out[f"{name} {path}"] = facts
    for reader, keys in manifest_keys().items():
        out[f"fortis.project/v1 {reader}"] = keys
    return out


# ------------------------------------------------------------------ the corpus

def corpus():
    """Every conformance program and package: its verdict and a digest of its expectation (X-1329)."""
    sys.path.insert(0, HERE)
    from release_results import program_entry  # noqa: E402  (the release's reading of a program's first lines)
    out = {}
    programs = os.path.join(ROOT, "conformance", "programs")
    for name in sorted(os.listdir(programs)):
        if name.endswith(".ft"):
            with open(os.path.join(programs, name), encoding="utf-8") as fh:
                _, verdict, declared, _, expected = program_entry(name, fh.read())
            out["PRG-" + name[:-3]] = [verdict, digest(json.dumps([sorted(declared), expected]))]
    packages = os.path.join(ROOT, "conformance", "packages")
    for name in sorted(os.listdir(packages)):
        ex = os.path.join(packages, name, "expect.json")
        if os.path.exists(ex):
            with open(ex, encoding="utf-8") as fh:
                e = json.load(fh)
            declared = sorted(set(e.get("codes") or ([e["code"]] if e.get("code") else [])))
            out["PKG-" + name] = [e.get("verdict"), digest(json.dumps([declared, e.get("expected")]))]
    return out


# ------------------------------------------------------------------ comparison

def version_of(version):
    """A version's numbers, (major, minor, ...), or None when it is absent or not dotted integers."""
    m = re.fullmatch(r"\d+(?:\.\d+)*", str(version or ""))
    return tuple(int(x) for x in m.group(0).split(".")) if m else None


def major_moved(old, new):
    """Whether a kit's major version moved up, a strictly greater integer (X-1341): the one thing that lets a kit's
    surface change. A version deleted, unreadable, lowered or kept is no such move."""
    o, n = version_of(old), version_of(new)
    return o is not None and n is not None and n[0] > o[0]


def compare_module(module, mo, mn):
    """A module's own entry: its package kept, its version never deleted, made unreadable or lowered (X-1341)."""
    if mn.get("package") != mo.get("package"):
        return [(f"surface {module}", f"its package {mo.get('package')} is now {mn.get('package')}")]
    o, n = version_of(mo.get("version")), version_of(mn.get("version"))
    if o is not None and n is None:
        return [(f"surface {module}", f"its package's version {mo.get('version')} is gone or unreadable ({json.dumps(mn.get('version'))})")]
    if o is not None and n < o:
        return [(f"surface {module}", f"its package's version {mo.get('version')} is lowered to {mn.get('version')}")]
    return []


MODIFIER_WORDS = ("trusted", "pure", "noalloc", "async", "try", "recovers")


def without_coercion(head):
    """A head as it was before its function was marked `coercion` (LR 8.5, X-1413): the mark adds a use, a parameter
    may name the function, and implies `pure`, so the head without the word and with `pure` is the same surface."""
    before, sep, after = head.partition(" func ")
    words = before.split()
    if not sep or "coercion" not in words:
        return head
    words.remove("coercion")
    prefix = [w for w in words if w not in MODIFIER_WORDS] + [m for m in MODIFIER_WORDS if m in words or m == "pure"]
    return " ".join(prefix) + " func " + after


def grown(o, n):
    """Whether a class only gained fields, each after the ones it had and each with an initialiser: growth, which no
    program that constructs, reads or derives the class can tell (X-1408, for review; `HttpLimits.fileBytes`). Or an
    aspect only gained parameters in its head, each after the ones it had and each with a default, and is otherwise the
    same: growth, which no application of it can tell, since a parameter left out takes its default (X-1417, for
    review; the HTTP aspect's `scopes:`)."""
    if n is not None and o.get("kind") == "aspect":
        if set(o) != set(n) or any(o[f] != n[f] for f in o if f != "head"):
            return False
        before, old, after = head_params(o.get("head") or "")
        nbefore, new, nafter = head_params(n.get("head") or "")
        return (before == nbefore and after == nafter and len(new) > len(old) and new[:len(old)] == old
                and all(" = " in p for p in new[len(old):]))
    if n is None or set(o) != set(n) or any(o[f] != n[f] for f in o if f != "fields"):
        return False
    before, after = o.get("fields"), n.get("fields")
    return (isinstance(before, list) and isinstance(after, list) and len(after) > len(before) and after[:len(before)] == before
            and all(" = " in f for f in after[len(before):]))


# a `fails` clause at the end of a head, or before its `where` clause (8.1): the clause LR 4.4's compatible change 2
# writes where there was none
FAILS_CLAUSE = re.compile(r" fails [A-Za-z_][\w.]*(?:, [A-Za-z_][\w.]*)*(?= where |$)")


def narrowed_failures(old, new):
    """Whether the failure set `new` is `old` narrowed (LR 4.4, compatible change 2; X-1401): an open set may become
    any closed set, or an open one naming fewer identities; a closed set only one naming fewer. A set that appears or
    disappears is no narrowing."""
    if old == new:
        return True
    if not isinstance(old, dict) or not isinstance(new, dict):
        return False
    o, n = set(old.get("identities") or []), set(new.get("identities") or [])
    if old.get("open"):
        return not new.get("open") or n <= o
    return not new.get("open") and n <= o


def narrowed(old, new):
    """Whether a declaration's entry changed only as LR 4.4's compatible change 2 allows (X-1401): a `fails` bound
    written on a head that had none, so its failure set closes, or a failure set that narrows, every other field the
    same. A bound removed, changed or widened, and a set that widens, are changes."""
    if not isinstance(new, dict) or set(old) != set(new):
        return False
    if any(old[f] != new[f] for f in old if f not in ("head", "failures")):
        return False
    oh, nh = old.get("head"), new.get("head")
    if oh != nh:
        if not isinstance(oh, str) or not isinstance(nh, str) or FAILS_CLAUSE.search(oh):
            return False
        m = FAILS_CLAUSE.search(nh)
        if m is None or nh[:m.start()] + nh[m.end():] != oh:
            return False
    return narrowed_failures(old.get("failures"), new.get("failures"))


def compare_surface(old, new):
    """(subject, problem) for each removal or change; a kit's change is allowed when its major version moved up, a
    strictly greater integer (semantic versioning within compatibility sets, Platform 1.3), a core module's never
    within the release line; a kit's version deleted or lowered is itself a change (X-1341). A function newly marked
    `coercion` is not changed (`without_coercion`). A failure set narrowed, by a `fails` bound written where there
    was none or otherwise, is LR 4.4's compatible change 2 and no change here (X-1401)."""
    new = {k: (dict(v, head=without_coercion(v["head"])) if isinstance(v, dict) and isinstance(v.get("head"), str) else v) for k, v in new.items()}
    out = []
    for key, o in sorted(old.items()):
        module = key.split(" ", 1)[0]
        mo, mn = old.get(module, {}), new.get(module)
        if " " not in key:
            if mn is None:
                out.append((f"surface {module}", "the module is gone"))
            else:
                out += compare_module(module, mo, mn)
            continue
        if mn is None:
            continue                                        # reported once, for the module
        n = new.get(key)
        if n == o or grown(o, n) or narrowed(o, n):
            continue
        if mo.get("package") != "fortis" and mn.get("package") == mo.get("package") and major_moved(mo.get("version"), mn.get("version")):
            continue                                        # a kit's new major version may break
        what = "is gone" if n is None else "changed: " + "; ".join(
            f"{f} {json.dumps(o.get(f))} is now {json.dumps(n.get(f))}" for f in sorted(set(o) | set(n)) if o.get(f) != n.get(f))
        out.append((f"surface {key}", what + ("" if mo.get("package") == "fortis" else f" (kit {mo.get('package')} still at {mn.get('version')})")))
    return out


def compare_codes(old, new):
    out = []
    for code, o in sorted(old.items()):
        n = new.get(code)
        if n is None:
            out.append((f"codes {code}", "the code is gone from docs/agent/codes.md"))
            continue
        if n["class"] != o["class"]:
            out.append((f"codes {code}", f"its class {o['class']!r} is now {n['class']!r}"))
        lost = sorted(set(o["rules"]) - set(n["rules"]))
        if lost:
            out.append((f"codes {code}", f"its row no longer names {', '.join(lost)}"))
    return out


def compare_schemas(old, new):
    out = []
    for key, o in sorted(old.items()):
        n = new.get(key)
        if key.startswith("fortis.project/v1 "):
            gone = sorted(set(o) - set(n or []))
            if gone:
                out.append((f"schemas {key}", f"the manifest keys {', '.join(gone)} are gone"))
            continue
        if n is None:
            out.append((f"schemas {key}", "the path is gone"))
            continue
        for f in FACTS:
            if (f in o or f in n) and n.get(f) != o.get(f):
                out.append((f"schemas {key}", f"its {f} {json.dumps(o.get(f))} is now {json.dumps(n.get(f))}"))
        if "enum" in n and "enum" not in o:
            out.append((f"schemas {key}", f"it is now restricted to the enumeration {json.dumps(n['enum'])}"))
        dropped = [v for v in o.get("enum", []) if v not in n.get("enum", [])]
        if "enum" in o and dropped:
            out.append((f"schemas {key}", f"its enumeration no longer has {json.dumps(dropped)}"))
        optional = sorted(set(o.get("required", [])) - set(n.get("required", [])))
        if optional:
            out.append((f"schemas {key}", f"{', '.join(optional)} no longer required"))
    return out


def compare_corpus(old, new):
    out = []
    for fid, (verdict, expectation) in sorted(old.items()):
        n = new.get(fid)
        if n is None:
            out.append((f"corpus {fid}", "the fixture is gone"))
        elif n[0] != verdict:
            out.append((f"corpus {fid}", f"its verdict {verdict} is now {n[0]}"))
        elif n[1] != expectation:
            out.append((f"corpus {fid}", "its expectation (declared codes or output) changed"))
    return out


COMPARE = {"surface": compare_surface, "codes": compare_codes, "schemas": compare_schemas, "corpus": compare_corpus}
BUILD = {"surface": surface, "codes": codes, "schemas": schemas, "corpus": corpus}


def additions(part, old, new):
    """How many entries the tree adds to the baseline (allowed)."""
    return len(set(new) - set(old))


# ------------------------------------------------------------------ files, the tag and the verdict

def dump(doc):
    """One entry per line, so that a reviewer reads a change to the baseline in its diff."""
    if isinstance(doc, dict):
        inner = ",\n".join(f"{json.dumps(k, ensure_ascii=False)}: {json.dumps(v, ensure_ascii=False, sort_keys=True)}" for k, v in sorted(doc.items()))
        return "{\n" + inner + "\n}\n"
    return json.dumps(doc, ensure_ascii=False, indent=1) + "\n"


def baseline_path(part, base=None):
    return os.path.join(base or BASELINE, part + ".json")


def tagged(tag=TAG):
    return subprocess.run(["git", "rev-parse", "--verify", "--quiet", f"refs/tags/{tag}"], cwd=ROOT, capture_output=True).returncode == 0


def exceptions_grown(tagged_text, current_text) -> bool:
    """Whether exceptions.json only adds to the tagged release's: an exception the promise allows is decided after the
    release (LR 4.8; the owner's decision of 10 December 2026, review Q8, is the first), so the file may grow, but none
    of the tag's exceptions is removed or changed, and nothing else in the file changes."""
    try:
        old, new = json.loads(tagged_text), json.loads(current_text)
    except (TypeError, ValueError):
        return False
    kept = old.get("exceptions", [])
    return ({k: v for k, v in old.items() if k != "exceptions"} == {k: v for k, v in new.items() if k != "exceptions"}
            and new.get("exceptions", [])[:len(kept)] == kept)


def frozen_problems(base=None, tag=TAG):
    """Once the release is tagged, each baseline file must be the tag's (X-1329), but for exceptions.json, which may
    only grow (`exceptions_grown`)."""
    if not tagged(tag):
        return []
    out = []
    rel_base = shown(base or BASELINE)          # `git show TAG:PATH` reads a tree path, `/` on every host (D-2200)
    for f in [p + ".json" for p in PARTS] + ["exceptions.json"]:
        rel = f"{rel_base}/{f}"
        r = subprocess.run(["git", "show", f"{tag}:{rel}"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8")
        cur = open(os.path.join(ROOT, rel), encoding="utf-8").read() if os.path.exists(os.path.join(ROOT, rel)) else None
        if r.returncode == 0 and f == "exceptions.json" and cur is not None and exceptions_grown(r.stdout, cur):
            continue
        if r.returncode != 0 or r.stdout != cur:
            out.append((f"baseline {rel}", f"differs from the tagged release's ({tag}): the baseline is frozen once the release is tagged"
                        + (", and its exceptions may only be added to" if f == "exceptions.json" else "")))
    return out


def exceptions(base=None):
    p = os.path.join(base or BASELINE, "exceptions.json")
    if not os.path.exists(p):
        return {}
    with open(p, encoding="utf-8") as fh:
        return {e["subject"]: e for e in json.load(fh).get("exceptions", [])}


def check(current=None, base=None):
    """(problems, allowed, added): each removal or change as (subject, what), those exceptions.json allows, and the
    additions per part."""
    problems, allowed, added = [], [], {}
    allow = exceptions(base)
    for part in PARTS:
        p = baseline_path(part, base)
        if not os.path.exists(p):
            problems.append((f"baseline {part}", f"no baseline at {shown(p)}: write it with --write at the release's cut"))
            continue
        with open(p, encoding="utf-8") as fh:
            old = json.load(fh)
        new = current[part] if current is not None else BUILD[part]()
        for subject, what in COMPARE[part](old, new):
            (allowed if subject in allow else problems).append((subject, what if subject not in allow else f"{what} (allowed: {allow[subject].get('id')}, {allow[subject].get('reason')})"))
        added[part] = additions(part, old, new)
    problems += frozen_problems(base)
    return problems, allowed, added


def write(base=None):
    if tagged():
        print(f"stability: the baseline is frozen: {TAG} is tagged, and the promise is kept against the tagged baseline")
        return 1
    base = base or BASELINE
    os.makedirs(base, exist_ok=True)
    for part in PARTS:
        doc = BUILD[part]()
        with open(baseline_path(part, base), "w", encoding="utf-8", newline="") as fh:
            fh.write(dump(doc))
        print(f"stability: wrote {shown(baseline_path(part, base))} ({len(doc)} entries)")
    ex = os.path.join(base, "exceptions.json")
    if not os.path.exists(ex):
        with open(ex, "w", encoding="utf-8", newline="") as fh:
            fh.write(json.dumps({"about": "Changes the stability promise allows (LR 4.8): each names the problem's subject, the register ID that decided it and why.",
                                 "exceptions": []}, indent=1) + "\n")
    return 0


def main(argv):
    known = {"--json", "--write"}
    if any(a not in known for a in argv):
        print(f"stability: unknown argument {next(a for a in argv if a not in known)}; usage: stability_check.py [--json] [--write]", file=sys.stderr)
        return 2
    if "--write" in argv:
        return write()
    try:
        problems, allowed, added = check()
    except (RuntimeError, OSError, subprocess.TimeoutExpired) as e:
        print(f"stability: FAIL: {e}")
        return 1
    for subject, what in problems:
        print(f"FAIL {subject}: {what}")
    for subject, what in allowed:
        print(f"allowed {subject}: {what}")
    summary = "; ".join(f"{part}: {n} added" for part, n in added.items())
    print(f"stability ({RELEASE} baseline): {len(problems)} removed or changed, {len(allowed)} allowed by exceptions.json; {summary}: " + ("OK" if not problems else "FAIL"))
    if "--json" in argv:
        os.makedirs(os.path.dirname(OUT), exist_ok=True)
        with open(OUT, "w", encoding="utf-8", newline="") as fh:
            json.dump({"release": RELEASE, "ok": not problems, "problems": [{"subject": s, "what": w} for s, w in problems],
                       "allowed": [{"subject": s, "what": w} for s, w in allowed], "added": added}, fh, indent=1)
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
