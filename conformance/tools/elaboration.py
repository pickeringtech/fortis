"""The Dependency injection kit's elaboration as the reference toolchain reads it (SP-08; D-90).

A module that uses the kit's syntax is checked as `fortisc elaborate` writes it, and its core records are located
through the elaboration's line origins; a module whose elaboration fails is reported by the kit's findings alone.
These mirror fortis-di's `scan::uses_di`, `source` and `report`, so that the reference checker reads every module,
alone or in a package, exactly as the production frontend does: the core exempts the kit's `context` head only
because the kit elaborates and validates it before the check."""
from __future__ import annotations

import json
import os
import subprocess
import sys
from typing import Dict, List, Optional, Tuple

import lexer

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
HEAD_PREFIX = ("export", "server", "client", "hybrid")


def uses_di(text: str) -> bool:
    """Whether a module uses the kit's syntax, read as tokens so that words in strings and comments do not count:
    an `inject` member, or a `context` head (first on its line after `export` and a prefix, a name after it)."""
    if "inject" not in text and "context" not in text:
        return False
    try:
        toks = lexer.lex(text)
    except Exception:  # noqa: BLE001  (text that does not lex is read line by line)
        return _uses_di_lines(text)
    word = ("KW", "LOWER")
    for i, t in enumerate(toks):
        if t.kind in word and t.text == "inject":
            return True
        if t.kind in word and t.text == "context":
            j = i
            while j > 0 and toks[j - 1].line == t.line and toks[j - 1].text in HEAD_PREFIX:
                j -= 1
            first = j == 0 or toks[j - 1].line < t.line or toks[j - 1].kind in ("NL", "NEWLINE")
            nxt = toks[i + 1] if i + 1 < len(toks) else None
            if first and nxt is not None and nxt.line == t.line and nxt.kind in ("UPPER", "LOWER"):
                return True
    return False


def _uses_di_lines(text: str) -> bool:
    for line in text.split("\n"):
        code = line.split("//")[0]
        t = code.lstrip()
        for w in ("export ", "server ", "client ", "hybrid "):
            if t.startswith(w):
                t = t[len(w):].lstrip()
        if t.startswith("context ") or ("inject" in code.replace("{", " ").split() and "inject " in code):
            return True
    return False


def elaborate(path: str, src: str) -> Tuple[str, List[dict], Optional[List[int]], int]:
    """Read the host and DI stages only; Python owns the later model elaboration.

    The source snapshot travels through stdin, while PATH retains package identity
    and diagnostic locations. Generated private calls are never imported as trusted.
    """
    # a relative path is the caller's, read from the working directory; the corpus tools name a file from the root (D-2327)
    cwd = None if os.path.exists(path) else ROOT
    r = subprocess.run([FORTISC, "elaborate", "--before-models", "--source-stdin", "--origins", path],
                       input=src.encode("utf-8"), capture_output=True, cwd=cwd, timeout=60)
    r.stdout, r.stderr = r.stdout.decode("utf-8"), r.stderr.decode("utf-8")
    errs = [json.loads(line) for line in r.stderr.splitlines() if line.startswith("{")]
    records = [e for e in errs if "code" in e]
    if r.returncode and not records:
        raise RuntimeError(f"DI source elaboration failed (exit {r.returncode}): {r.stderr.strip()}")
    provenance = next((e for e in errs if "origins" in e), {})
    origins = provenance.get("origins") or None
    source_lines = provenance.get("source_lines") or len(src.split("\n"))
    return ((r.stdout[:-1] if r.stdout.endswith("\n") else r.stdout),
            records, origins, source_lines)


def read(path: str, src: str) -> Tuple[str, List[dict], Optional[List[int]], int]:
    """A module as the core reads it (PATH as the records should name it): (the text, the kits' records, the source
    line of each line of the text, the lines past which the text is generated). The Runtime host kit's `application`
    head is elaborated here (checker/heads.py, as fortis-di's `application` module does); a module that uses the
    Dependency injection kit runs the production host/DI stages, then Python elaborates its models."""
    if ROOT not in sys.path:
        sys.path.insert(0, ROOT)
    from checker import heads
    import diagnostics
    if uses_di(src):
        from checker import models
        text, recs, origins, source_lines = elaborate(path, src)
        if recs:
            return src, recs, None, source_lines
        e = models.elaborate(text, path)
        if e.problems:
            recs = [diagnostics.make(p["code"], p["message"], p["rule"], path,
                                     p["line"], p["column"], p["fields"]) for p in e.problems]
            return src, remap(recs, origins, source_lines), None, source_lines
        if e.origins is None:
            return e.text, [], origins, source_lines
        composed = [origins[line-1] if origins and 1 <= line <= len(origins) else line for line in e.origins]
        return e.text, [], composed, source_lines if origins else e.source_lines
    e = heads.elaborate(src, path)
    if e.problems:
        recs = [diagnostics.make(p["code"], p["message"], p["rule"], path, p["line"], p["column"], p["fields"]) for p in e.problems]
        return src, recs, None, e.source_lines
    return e.text, [], e.origins, e.source_lines


def remap(recs: List[dict], origins: Optional[List[int]], source_lines: int) -> List[dict]:
    """A record found in generated code moves to the declaration it was generated from (fortis-di `remap`)."""
    if not origins:
        return recs
    for r in recs:
        line = r.get("line", 0)
        if 1 <= line <= len(origins):
            if line > source_lines:
                r.setdefault("fields", {})["generated_line"] = line
                r["column"] = 1
                r.pop("correction", None)       # an edit of generated code is no edit the reader can make
            else:
                # the correction's edits name elaborated lines too: they move with the record (D-1037)
                for e in (r.get("correction") or {}).get("edits", []):
                    for k in ("line", "end_line"):
                        if isinstance(e.get(k), int) and 1 <= e[k] <= len(origins):
                            e[k] = origins[e[k] - 1]
            r["line"] = origins[line - 1]
    return recs


def _checkout_name(file: str) -> Optional[str]:
    """`file` relative to the checkout with `/`, or None for a file on another drive than the checkout (Windows)."""
    try:
        return os.path.relpath(file, ROOT).replace(os.sep, "/")
    except ValueError:
        return None


def report(records: List[dict], modules) -> List[dict]:
    """The kit's records joined to the core's for a set of modules (each with `file`, `di_records`, `origins`,
    `source_lines`), as fortis-di's `report` joins them: a module whose elaboration failed keeps only its kit
    findings; the core records of the others are remapped through their origins."""
    # the kit's findings in one order, by file, line and column, whatever order the modules were read in
    di = sorted((r for m in modules for r in m.di_records), key=lambda r: (r.get("file", ""), r.get("line", 0), r.get("column", 0)))
    failed = {os.path.abspath(r["file"]) for r in di}
    # by the file's absolute path: a record names its file as the caller spelt it, relative to the working directory,
    # which is the repository root only when the check runs there (D-1134)
    by_file: Dict[str, object] = {os.path.abspath(m.file): m for m in modules}
    # and by the name a record gives a file of the checkout, relative to it with `/` on every host (resolve.rel; D-2200)
    by_file.update({k: m for m in modules if (k := _checkout_name(m.file)) is not None})
    out = []
    for r in records:
        if os.path.abspath(r.get("file", "")) in failed:
            continue
        m = by_file.get(r.get("file", "")) or by_file.get(os.path.abspath(r.get("file", "")))
        if m is not None and m.origins:
            remap([r], m.origins, m.source_lines)
        out.append(r)
    return out + di
