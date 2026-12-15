"""DEL-26 runner: the core library modules against their DEL-06 signatures.

For each of `fortis.prelude`, `fortis.text`, `fortis.collections` and `fortis.numeric`:
  1. every signature of `reference/library/<m>.ft` appears in `library/fortis/<m>.ft` with the same text once
     `trusted` and the body are removed (no signature missing, changed or added);
  2. every signature has a Fortis body or is a `trusted` intrinsic with a contract comment (`// intrinsic: …`)
     directly above it, and the intrinsic is registered in `interpreter/intrinsics.py` (0 missing);
  3. the module checks with 0 diagnostics on the reference checker (package `fortis`);
  4. every `pure`/`noalloc` claim of the reference is carried (implied by 1) and satisfied (implied by 3 for
     bodies; intrinsics are labelled trusted, 11.3);
  5. every row of the standard packages' effect data (reference/library/effects; D-112) names an operation its module
     declares; where the implementation gives that operation a Fortis body, the row declares at least the effects the
     body's summary has (a signature module's operations are bodiless, so callers see the row, not the body).

  python3 -I conformance/tools/library_check.py [--json]"""
from __future__ import annotations

import json
import os
import re
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, "conformance", "tools"))
MODULES = ("prelude", "text", "collections", "numeric", "time", "money", "host", "config", "security", "regex")
KITS = os.path.join(ROOT, "reference", "library", "kits")
# a named contract may come before `trusted` as well as after it (`export PublicApi trusted func health()`; D-3140)
SIG = re.compile(r"^\s*(export\s+)?(?:[A-Z]\w*\s+)*(trusted\s+)?((?:[A-Z]\w*\s+)*(?:pure\s+)?(?:noalloc\s+)?(?:async\s+)?(?:try\s+)?(?:recovers\s+)?(?:coercion\s+)?)func\s+(\w+)")   # `coercion` last (LR 8.5)


def signatures(path: str, *, include_private: bool = False) -> dict:
    """Public signatures by default; the effect audit also checks private operations (D-1181).
    {key: {"text": normalised signature, "trusted": bool, "line": n, "contract": str|None, "body": bool}}"""
    out, owner, kind = {}, None, None
    with open(path, encoding="utf-8") as source:
        lines = source.read().split("\n")
    for i, l in enumerate(lines):
        m = re.match(r"export (class|enum|interface) (\w+)", l)
        if m:
            kind, owner = m.group(1), m.group(2)
        if l.startswith("}") or l.rstrip().endswith("{}"):
            owner, kind = None, None                     # `export class X implements Authority {}` closes on its own line
            continue
        sm = SIG.match(l)
        if not sm or kind == "interface":
            continue
        if not sm.group(1) and not include_private:
            continue                                      # a helper the module keeps to itself (X-576): no program can call it
        key = (owner + "." if owner else "") + sm.group(4)
        text = l.strip()
        body = False
        if " => " in text:
            text, body = text.split(" => ", 1)[0], True
        elif text.endswith(" {"):
            text, body = text[:-2], True
        text = re.sub(r"\btrusted\s+", "", text).strip()
        prev = lines[i - 1].strip() if i > 0 else ""
        contract = prev[len("// intrinsic:"):].strip() if prev.startswith("// intrinsic:") else None
        out[key] = {"text": text, "trusted": bool(sm.group(2)), "line": i + 1, "contract": contract, "body": body}
    return out


def registered(key: str, receiver: bool) -> bool:
    from interpreter import intrinsics
    if "." not in key:
        return key in intrinsics.FUNCS
    t, n = key.split(".", 1)
    table = intrinsics.METHODS if receiver else intrinsics.ASSOC
    return (t, n) in table or (t, n) in intrinsics.METHODS or (t, n) in intrinsics.ASSOC


def effect_data_problems(summaries: dict) -> list:
    """Each effect-data row names a declared operation of its module, and covers what the implementation's body proves
    when it has one (D-112). `summaries`: {core module: {label: Summary}} of the implementation modules."""
    from checker.effects import DECLARABLE, effect_data
    trusted_effects = effect_data()
    out = []
    for (module, owner, name), effs in sorted(trusted_effects.items(), key=lambda kv: (kv[0][0], kv[0][1] or "", kv[0][2])):
        key = (owner + "." if owner else "") + name
        short = module[len("fortis."):] if module.startswith("fortis.") else module
        if short in MODULES:
            ref = signatures(os.path.join(ROOT, "reference", "library", short + ".ft"), include_private=True)
            impl = signatures(os.path.join(ROOT, "library", "fortis", short + ".ft"), include_private=True)
            if key not in ref:
                out.append(f"effect data: {module} {key} ({', '.join(effs)}) names no operation of the module")
            elif key in impl and impl[key]["body"]:
                label = f"method {owner}.{name}" if owner else f"function {name}"
                s = summaries.get(short, {}).get(label)
                # what the body proves: an effect a callback parameter's type only permits is not proved (D-2880)
                proved = {e for e in s.effects if s.status(e) == "violated"} & set(DECLARABLE) if s is not None else None
                if proved is None:
                    out.append(f"effect data: {module} {key}: the implementation's body has no summary ({label})")
                elif proved - set(effs):
                    out.append(f"effect data: {module} {key} declares {', '.join(effs)}, but its implementation's body has {', '.join(sorted(proved))}")
        else:
            prof = os.path.join(ROOT, "reference", "library", "kits", module + ".ft")
            if not os.path.exists(prof) or key not in signatures(prof, include_private=True):
                out.append(f"effect data: {module} {key} ({', '.join(effs)}) names no operation of the module")
    print(f"effect data: {len(trusted_effects)} rows, {len(out)} problems")
    return out


# Trusted operations whose result is a heap type and which allocate nothing all the same: an empty collection (LR C.3;
# D-3010), the fixed collections, which are inline (X-1177), and a route group, which the head reads when the program
# is checked and which has no value when it runs (X-923). `allocation_problems` names every other one that lacks
# `alloc` (D-2880, D-3140).
ALLOCATION_FREE = {"List.default", "Map.default", "Set.default", "OrderedMap.default", "FixedList.default",
                   "FixedMap.default", "FixedMap.keys", "FixedMap.values", "Routes.of"}
HEAP_RESULT = re.compile(r"\b(String|Bytes|BigInt|List|Array|Map|OrderedMap|Set|FixedList|FixedMap)\b")


def trusted_operations(kits: str = KITS) -> dict:
    """Every operation whose effects a caller reads from the effect data alone, because no Fortis body proves them
    (LR 11.3): a core module's signature whose implementation is `trusted`, and every `trusted` signature of a kit
    module (`kits`, one `<module>.ft` each). {(module, key): signature row}"""
    out = {}
    for short in MODULES:
        ref = signatures(os.path.join(ROOT, "reference", "library", short + ".ft"), include_private=True)
        impl = signatures(os.path.join(ROOT, "library", "fortis", short + ".ft"), include_private=True)
        for key, r in ref.items():
            i = impl.get(key)
            if r["trusted"] and not (i is not None and i["body"]):
                out[(f"fortis.{short}", key)] = r
    for f in sorted(os.listdir(kits)):
        if f.endswith(".ft"):
            for key, r in signatures(os.path.join(kits, f), include_private=True).items():
                if r["trusted"] and not r["body"]:
                    out[(f[:-3], key)] = r
    return out


def heap_classes(kits: str = KITS) -> set:
    """The library's classes a value of which holds heap storage, so that making one allocates: a class with a field of
    a heap type (a built-in one, HEAP_RESULT, or such a class), and a kit's opaque handle, a class whose one field is
    its private `handle`, whose state the host keeps (D-2330: `Tls`, `RunningServer`, `Client`, `Routes`). A core
    type's `handle: Void` only stands for the built-in representation, which HEAP_RESULT judges (D-3140)."""
    paths = [(os.path.join(ROOT, "reference", "library", m + ".ft"), False) for m in MODULES]
    paths += [(os.path.join(kits, f), True) for f in sorted(os.listdir(kits)) if f.endswith(".ft")]
    classes = {}
    for path, kit in paths:
        owner = None
        with open(path, encoding="utf-8") as source:
            for line in source:
                m = re.match(r"export (class|enum|interface|error|mixin|contract|aspect) (\w+)", line)
                if m:
                    owner = m.group(2) if m.group(1) == "class" and not line.rstrip().endswith("{}") else None
                    if owner is not None:
                        classes.setdefault(owner, []).append((kit, []))
                    continue
                if line.startswith("}"):
                    owner = None
                    continue
                f = re.match(r"^\s+(?:export\s+)?(\w+)\s*:\s*([^=]+?)\s*(?:=.*)?$", line)
                if owner is not None and f and not line.strip().startswith("//") and "func " not in line:
                    classes[owner][-1][1].append((f.group(1), f.group(2)))
    heap, changed = set(), True
    while changed:
        changed = False
        for name, shapes in classes.items():
            if name in heap:
                continue
            for kit, fields in shapes:
                opaque = kit and fields and all(n == "handle" for n, _ in fields)
                if opaque or any(heap_type(t, heap) for n, t in fields if n != "handle"):
                    heap.add(name)
                    changed = True
                    break
    return heap


def heap_type(text: str, heap: set) -> bool:
    """Whether a value of the type `text` holds heap storage: a built-in heap type that is not a view, or a class of
    `heap` (a type parameter, a view and a loan are not)."""
    if HEAP_RESULT.search(text) and "View" not in text:
        return True
    return any(n in heap for n in re.findall(r"\b[A-Z]\w*", text))


def allocation_problems(summaries: dict, kits: str = KITS, data: dict | None = None) -> list:
    """`noalloc` and `pure` are checked promises (D-2880, D-3140): a caller sees a library operation's `trusted`
    signature and its effect row, never its implementation, so the row must say what the implementation does. Three
    cases: an operation of a core module written in Fortis whose body the checker proves allocates without saying so;
    a trusted operation of a core or kit module with no row at all, which every caller would read as having no
    effect, `pure noalloc` (an operation that has none says so with an empty row and its `why`); and a trusted
    operation whose row lacks `alloc` though it returns a new heap value (text, bytes, a collection, a library class
    holding one, or a kit's opaque handle), but for ALLOCATION_FREE. An operation the reference signatures do not
    declare is out of every caller's reach."""
    from checker.effects import effect_data
    data = effect_data() if data is None else data
    out = []
    for short in MODULES:
        ref = signatures(os.path.join(ROOT, "reference", "library", short + ".ft"), include_private=True)
        impl = signatures(os.path.join(ROOT, "library", "fortis", short + ".ft"), include_private=True)
        for key, r in sorted(ref.items()):
            if re.search(r"\bnoalloc\b", r["text"]):
                continue
            owner, name = key.split(".", 1) if "." in key else (None, key)
            if "alloc" in data.get((f"fortis.{short}", owner, name), ()):
                continue
            i = impl.get(key)
            if i is not None and i["body"]:
                s = summaries.get(short, {}).get(f"method {owner}.{name}" if owner else f"function {name}")
                if s is not None and "alloc" in s.effects and s.status("alloc") == "violated":
                    out.append(f"allocation: fortis.{short} {key} allocates in its body, but its effect facts do not say `alloc` (D-2880)")
    heap = heap_classes(kits)
    for (module, key), r in sorted(trusted_operations(kits).items()):
        owner, name = key.split(".", 1) if "." in key else (None, key)
        row = data.get((module, owner, name))
        if row is None:
            out.append(f"effects: {module} {key} is trusted and has no effect row, so every caller reads it as having no "
                       f"effect, `pure noalloc`: give it its row in reference/library/effects, an empty one with its `why` "
                       f"when it has none (D-3140)")
            continue
        if "alloc" in row or re.search(r"\bnoalloc\b", r["text"]) or key in ALLOCATION_FREE:
            continue
        result = r["text"].split(" where ", 1)[0]
        result = result[result.rfind(")") + 1:].strip()
        if heap_type(result, heap):
            out.append(f"allocation: {module} {key} returns a new {result}, but its effect facts do not say `alloc` (D-2880)")
    print(f"allocation: {len(out)} library operations allocate without saying so or have no effect row")
    return out


def main(argv):
    import lexer
    import names
    import parser
    from checker import check
    rec = parser.load_grammar(os.path.join(ROOT, "reference", "grammar", "fortis.ebnf"))
    lib = names.Library(rec)
    report, problems, summaries = {}, [], {}
    for mod in MODULES:
        ref = signatures(os.path.join(ROOT, "reference", "library", mod + ".ft"))
        impl = signatures(os.path.join(ROOT, "library", "fortis", mod + ".ft"))
        bodies, intrinsic, missing = [], [], []
        for key, r in ref.items():
            i = impl.get(key)
            if i is None:
                problems.append(f"{mod}: {key} is missing from the implementation")
                missing.append(key)
                continue
            if i["text"] != r["text"]:
                problems.append(f"{mod}: {key} signature differs:\n    reference: {r['text']}\n    library:   {i['text']}")
            if i["body"]:
                bodies.append(key)
            elif i["trusted"]:
                receiver = "(self" in i["text"] or "(editable self" in i["text"] or "(owned self" in i["text"]
                if not i["contract"]:
                    problems.append(f"{mod}: intrinsic {key} has no `// intrinsic:` contract above it (line {i['line']})")
                if not registered(key, receiver):
                    problems.append(f"{mod}: intrinsic {key} is not implemented in interpreter/intrinsics.py")
                    missing.append(key)
                intrinsic.append(key)
            else:
                problems.append(f"{mod}: {key} has neither a body nor `trusted`")
                missing.append(key)
        for key in impl:
            if key not in ref:
                problems.append(f"{mod}: {key} is in the implementation but not in the DEL-06 signatures")
        src = open(os.path.join(ROOT, "library", "fortis", mod + ".ft"), encoding="utf-8").read()
        records = [r for r in check.check_source(lib, src, f"library/fortis/{mod}.ft", module=f"fortis.{mod}", package="fortis") if r.get("code")]
        summaries[mod] = dict(check.LAST_TYPER.summaries)
        for r in records:
            problems.append(f"{mod}: checker {r['code']} line {r['line']}: {r['message'][:120]}")
        claims = sorted(k for k, r in ref.items() if re.search(r"\b(pure|noalloc)\b", r["text"]))
        report[mod] = {"signatures": len(ref), "bodies": bodies, "intrinsics": len(intrinsic), "missing": missing,
                       "diagnostics": len(records), "pure_or_noalloc_claims": claims}
        print(f"{mod:<12} {len(ref):3} signatures: {len(bodies):2} Fortis bodies, {len(intrinsic):3} intrinsics, "
              f"{len(missing)} missing, {len(records)} checker diagnostics, {len(claims)} pure/noalloc claims carried")
    problems += effect_data_problems(summaries)
    problems += allocation_problems(summaries)
    for p in problems:
        print("FAIL", p)
    if "--json" in argv:
        json.dump({"modules": report, "problems": problems}, open(os.path.join(ROOT, "conformance", "library_results.json"), "w", encoding="utf-8", newline=""), indent=1)
    print(f"\n{sum(r['signatures'] for r in report.values())} signatures, {len(problems)} problems")
    return 1 if problems else 0


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
