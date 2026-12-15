"""Grammar-driven recogniser for Fortis source, interpreting fortis.ebnf directly.

It is a memoised set-of-end-positions recogniser over the token stream from lexer.py, so
alternatives are tried exhaustively (no ordered choice) and ambiguity cannot hide a defect.
The special sequences of the grammar are mapped as follows:
  lowerIdent/upperIdent/INTEGER/FLOAT/DECIMAL/DURATION/STRING/TEMPLATE/RAWSTRING/BYTESTRING/NL
      -> token kinds from the lexer
  headBody   -> a balanced token sequence up to the matching "}"
The "<" and ">" of the refinement rule match only the lexer's REF_OPEN/REF_CLOSE tokens.
"""
from __future__ import annotations

import collections
import copy
import hashlib
import io
import os
import pickle
import re
import sys
from typing import Dict, List, Optional, Set, Tuple

import characters
import ebnf
from ebnf import Alt, Lit, Opt, Ref, Rep, Seq, Special
from lexer import KEYWORDS, Token  # noqa: F401  (Token re-exported for the runner)

# room to parse and check source at the nesting quota, 256 deep (lexer.limits): some 85 frames a level of brackets (D-2329)
sys.setrecursionlimit(100000)

_SPECIAL_KINDS = {
    "lowerIdent": ("LOWER",), "upperIdent": ("UPPER",), "INTEGER": ("INT",), "FLOAT": ("FLOAT",),
    "DECIMAL": ("DEC",), "DURATION": ("DUR",), "STRING": ("STR",), "TEMPLATE": ("STR",),
    "BLOCK": ("BLOCK",), "RAWSTRING": ("RAW",), "BYTESTRING": ("BYTES",), "NL": ("NL",), "keywordName": ("KW",),
}
_PLACEHOLDER = re.compile(r"^\s*[a-z_][A-Za-z0-9_]*\s*$")   # TEMPLATE: "${field}" names a payload field


class ParseFailure(Exception):
    def __init__(self, token: Token, expected: Set[str]):
        self.token = token
        self.expected = expected
        exp = ", ".join(sorted(expected)[:12])
        super().__init__(f"unexpected {token.kind} {characters.quote(token.text)} at {token.line}:{token.col}; expected one of: {exp}")


class Recogniser:
    def __init__(self, rules: Dict[str, object]):
        self.rules = dict(rules)
        # In the refinement rule, "<" and ">" are the refinement delimiters, not comparison operators.
        self.rules["refinement"] = Seq((Special("REF_OPEN"), Ref("refineBody"), Special("REF_CLOSE")))
        self.toks: List[Token] = []
        self.memo: Dict[Tuple[str, int], Set[int]] = {}
        self.node_memo: Dict[Tuple[int, int], Set[int]] = {}
        self.furthest = 0
        self.expected_at_furthest: Set[str] = set()

    # -- terminal matching -------------------------------------------------
    def _terminal(self, pos: int, ok: bool, desc: str) -> Set[int]:
        if ok:
            if pos + 1 > self.furthest:
                self.furthest = pos + 1
                self.expected_at_furthest = set()
            return {pos + 1}
        if pos == self.furthest:
            self.expected_at_furthest.add(desc)
        elif pos > self.furthest:
            self.furthest = pos
            self.expected_at_furthest = {desc}
        return set()

    def _lit(self, node: Lit, pos: int) -> Set[int]:
        t = self.toks[pos]
        ok = t.kind not in ("BLOCK", "STR", "RAW", "BYTES", "EOF", "REF_OPEN", "REF_CLOSE") and t.text == node.text
        return self._terminal(pos, ok, repr(node.text))

    def _special(self, node: Special, pos: int) -> Set[int]:
        name = node.text.split()[0] if node.text else ""
        if node.text in ("REF_OPEN", "REF_CLOSE"):
            return self._terminal(pos, self.toks[pos].kind == node.text, "<" if node.text == "REF_OPEN" else ">")
        raise AssertionError(f"unmapped special sequence: {node.text!r}")

    # -- rules ---------------------------------------------------------------
    def ends(self, node, pos: int) -> Set[int]:
        key = (id(node), pos)
        if key in self.node_memo:
            return self.node_memo[key]
        r = self._ends(node, pos)
        self.node_memo[key] = r
        return r

    def _ends(self, node, pos: int) -> Set[int]:
        if isinstance(node, Lit):
            return self._lit(node, pos)
        if isinstance(node, Ref):
            return self.rule(node.name, pos)
        if isinstance(node, Special):
            return self._special(node, pos)
        if isinstance(node, Opt):
            return {pos} | self.ends(node.body, pos)
        if isinstance(node, Rep):
            result = {pos}
            frontier = {pos}
            while frontier:
                new = set()
                for p in frontier:
                    new |= self.ends(node.body, p)
                frontier = new - result
                result |= new
            return result
        if isinstance(node, Seq):
            current = {pos}
            for item in node.items:
                nxt = set()
                for p in current:
                    nxt |= self.ends(item, p)
                current = nxt
                if not current:
                    break
            return current
        if isinstance(node, Alt):
            result = set()
            for opt in node.options:
                result |= self.ends(opt, pos)
            return result
        raise AssertionError(node)

    def rule(self, name: str, pos: int) -> Set[int]:
        key = (name, pos)
        if key in self.memo:
            return self.memo[key]
        kinds = _SPECIAL_KINDS.get(name)
        if kinds is not None:
            t = self.toks[pos]
            ok = t.kind in kinds
            if ok and name == "TEMPLATE":
                ok = all(_PLACEHOLDER.match(src) and src.strip() not in KEYWORDS for src, _, _ in t.interps)
                desc = "TEMPLATE (placeholders name payload fields: ${name})"
            else:
                desc = name
            r = self._terminal(pos, ok, desc)
        elif name == "headBody":
            r = self._head_body(pos)
        else:
            self.memo[key] = set()        # guard against left recursion
            r = self.ends(self.rules[name], pos)
        self.memo[key] = r
        return r

    def _head_body(self, pos: int) -> Set[int]:
        """A balanced token sequence up to the "}" that closes the head (LR 16): every closing
        delimiter must match the innermost open one."""
        closing = {"(": ")", "[": "]", "{": "}"}
        stack: List[str] = []
        i = pos
        while i < len(self.toks):
            t = self.toks[i]
            if t.kind == "EOF":
                return set()
            if t.kind == "REF_OPEN":
                stack.append("REF_CLOSE")
            elif t.kind == "REF_CLOSE":
                if not stack or stack.pop() != "REF_CLOSE":
                    return self._terminal(i, False, "matching refinement delimiter in head body")
            elif t.kind == "PUNCT" and t.text in closing:
                stack.append(closing[t.text])
            elif t.kind == "PUNCT" and t.text in (")", "]", "}"):
                if not stack:
                    if t.text == "}":
                        self.furthest = max(self.furthest, i)
                        return {i}
                    return self._terminal(i, False, "balanced head body")
                if stack.pop() != t.text:
                    return self._terminal(i, False, "matching delimiter in head body")
            i += 1
        return set()

    # -- entry points ------------------------------------------------------
    # -- parse tree --------------------------------------------------------
    # A tree is a tuple (ruleName, children); children are trees or Tokens. It is derived
    # from the memo tables after recognition, taking the first alternative that spans the
    # recognised range and, within a sequence or repetition, the longest span for each item
    # (greedy), so it is one derivation of a possibly ambiguous sentence. The ambiguity corpus
    # (DEL-02) is where the grammar is made unambiguous; until then this choice is documented.
    def derive(self, node, pos: int, end: int):
        if isinstance(node, (Lit, Special)):
            return [self.toks[pos]]
        if isinstance(node, Ref):
            name = node.name
            if name in _SPECIAL_KINDS:
                return [self.toks[pos]]
            if name == "headBody":
                return [(name, list(self.toks[pos:end]))]
            return [(name, self.derive(self.rules[name], pos, end))]
        if isinstance(node, Opt):
            if end == pos:
                return []
            return self.derive(node.body, pos, end)
        if isinstance(node, Rep):
            if end == pos:
                return []
            for p in sorted(self.ends(node.body, pos), reverse=True):     # longest item first (greedy, like the usual expression parse)
                if pos < p <= end and end in self.ends(node, p):
                    return self.derive(node.body, pos, p) + self.derive(node, p, end)
            raise AssertionError("no derivation for repetition")
        if isinstance(node, Seq):
            out = self._derive_seq(node.items, 0, pos, end)
            if out is None:
                raise AssertionError("no derivation for sequence")
            return out
        if isinstance(node, Alt):
            for opt in node.options:
                if end in self.ends(opt, pos):
                    return self.derive(opt, pos, end)
            raise AssertionError("no derivation for alternative")
        raise AssertionError(node)

    def _derive_seq(self, items, k: int, pos: int, end: int):
        if k == len(items):
            return [] if pos == end else None
        for p in sorted(self.ends(items[k], pos), reverse=True):     # longest first: `fail X()` binds the call to fail, a lambda takes its whole body
            if p > end:
                continue
            rest = self._derive_seq(items, k + 1, p, end)
            if rest is not None:
                return self.derive(items[k], pos, p) + rest
        return None

    def grammar_key(self) -> str:
        """The hash of this recogniser's rules (their complete repr: the frozen ebnf nodes print every field), part of
        every parse-cache key it uses. Computed once per recogniser; nothing changes its rules after construction."""
        key = getattr(self, "_grammar_key", None)
        if key is None:
            key = self._grammar_key = hashlib.sha256(repr(self.rules).encode("utf-8", "surrogatepass")).hexdigest()
        return key

    def parse(self, toks: List[Token], start: str = "module"):
        """Recognise, then return one parse tree for the whole input (trailing NLs allowed
        for fragments), with each list literal read as the `List.of(...)` it means (`list_literals`). Through the
        parse cache (`cached_parse`): a hit is the tree this method derives, around these very tokens."""
        return list_literals(self.parse_written(toks, start), toks, lambda again: self.parse_written(again, start), start)

    def parse_written(self, toks: List[Token], start: str = "module"):
        """`parse` of the text as written: a list literal stays a `listLit` or `constListLit` node (the tree the
        highlighter reads and `fortisc parse` prints)."""
        return cached_parse(toks, start, "recogniser:" + self.grammar_key(), lambda: self.derive_parse(toks, start))

    def derive_parse(self, toks: List[Token], start: str = "module"):
        """`parse` without the cache: recognise, then derive the tree."""
        self.recognise(toks, start)
        end = len(toks) - 1
        ends = self.rule(start, 0)
        if end not in ends and start != "module":
            end = max(e for e in ends if all(t.kind == "NL" for t in toks[e:len(toks) - 1]))
        return (start, self.derive(self.rules[start] if start not in _SPECIAL_KINDS else Ref(start), 0, end))

    def recognise(self, toks: List[Token], start: str = "module") -> None:
        self.toks = toks
        self.memo = {}
        self.node_memo = {}
        self.furthest = 0
        self.expected_at_furthest = set()
        end = len(toks) - 1  # index of EOF
        ends = self.rule(start, 0)
        if end in ends:
            return
        if start != "module":
            # a fragment: trailing NLs before EOF are allowed (a file ends with an implicit NL)
            for e in ends:
                if all(t.kind == "NL" for t in toks[e:end]):
                    return
        pos = min(self.furthest, end)
        raise ParseFailure(toks[pos], self.expected_at_furthest)


_GRAMMARS: Dict[Tuple[str, bytes], Tuple[dict, str]] = {}


def load_grammar(path: str) -> Recogniser:
    """A fresh recogniser for the grammar file at `path`. The file's rules are read once per process for each
    content of the file (the ebnf nodes are frozen and the recogniser copies the table, so no state is shared)."""
    with open(path, "rb") as f:
        text = f.read()
    known = _GRAMMARS.get((os.path.abspath(path), text))
    if known is None:
        rules, _ = ebnf.load(path)
        rec = Recogniser(rules)
        known = _GRAMMARS[(os.path.abspath(path), text)] = (rules, rec.grammar_key())
        return rec
    rec = Recogniser(known[0])
    rec._grammar_key = known[1]
    return rec


# ---------------------------------------------------------------- the parse cache (D-2230)
# A parse is cached as its tree, pickled with every leaf written as its index in the token list. A hit rebuilds the
# tree around the caller's own tokens, with fresh tuples and lists, so it is exactly the tree a fresh parse gives (the same structure,
# the very same token objects) and shares nothing with any other parse. The key is a hash of the parsing code (this
# file, the lexer, the ebnf loader), the parser's own key (its grammar; for the generated parser its module and the
# grammar file), the start rule and every field of every token. A failure is never cached, nor a tree that holds a
# leaf that is not one of the caller's tokens or a node twice. There is an in-process memo and an on-disk cache:
# FORTIS_PARSE_CACHE names its directory (default build/parse-cache in the checkout; `off` keeps only the memo), each
# version of the parsing code has a directory of its own, a new version removes the older ones, and an entry is
# written to a temporary file in its directory and renamed into place, so many processes can share it. A version's
# entries are held to FORTIS_PARSE_CACHE_MAX_MB (512 MB by default), the entries used longest ago removed first
# (bound_cache; D-2239). Clear it with `rm -rf build/parse-cache`. FORTIS_PARSE_CACHE_VERIFY=1 parses afresh on every
# hit and fails if the trees differ.
CACHE_ENV = "FORTIS_PARSE_CACHE"
CACHE_LIMIT_ENV = "FORTIS_PARSE_CACHE_MAX_MB"
VERIFY_ENV = "FORTIS_PARSE_CACHE_VERIFY"
CACHE_SCHEMA = b"fortis-parse-cache 3"
_HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_CACHE = os.path.join(_HERE, "..", "..", "build", "parse-cache")
_CODE_FILES = ("parser.py", "lexer.py", "ebnf.py")
_MEMO_LIMIT = 64 * 1024 * 1024          # bytes of encoded trees the in-process memo keeps, least recently used out
_memo: "collections.OrderedDict[str, bytes]" = collections.OrderedDict()
_memo_bytes = [0]
_state: Dict[str, object] = {}
STATS = {"hits": 0, "disk_hits": 0, "misses": 0, "uncached": 0, "stored": 0}


def file_key(*paths: str) -> str:
    """The hash of the files' contents, in order (once per process for each path): the code a cached value depends on."""
    known = _state.setdefault("files", {})
    digest = hashlib.sha256()
    for path in paths:
        path = os.path.abspath(path)
        if path not in known:
            with open(path, "rb") as f:
                known[path] = hashlib.sha256(f.read()).hexdigest()
        digest.update(path.encode("utf-8", "surrogatepass") + b"\0" + known[path].encode() + b"\0")
    return digest.hexdigest()


def code_key() -> str:
    """The hash of the parsing code shared by every parser: this file, the lexer and the ebnf loader. Each file is
    named by its base name, so two checkouts of one version share the key."""
    key = _state.get("code")
    if key is None:
        digest = hashlib.sha256(CACHE_SCHEMA)
        for base in _CODE_FILES:
            with open(os.path.join(_HERE, base), "rb") as f:
                digest.update(base.encode() + b"\0" + hashlib.sha256(f.read()).digest())
        key = _state["code"] = digest.hexdigest()
    return key


def cache_dir() -> Optional[str]:
    """The on-disk cache's directory for this version of the parsing code, or None when it is off."""
    where = os.environ.get(CACHE_ENV)
    if where is not None and where.strip().lower() in ("off", "0", "none", ""):
        return None
    return os.path.join(os.path.abspath(where or DEFAULT_CACHE), code_key()[:24])


def _token_text(toks) -> Optional[bytes]:
    """Every field of every token, and the form a reading's `match` stands for (`Token.rewritten`), as one text; None
    when a token is not the lexer's plain Token (another type, or one carrying other attributes beyond its fields),
    which is then parsed without the cache."""
    rows = []
    for t in toks:
        if type(t) is not Token or len(t.__dict__) != 6 + ("rewritten" in t.__dict__):
            return None
        rows.append((t.kind, t.text, t.line, t.col, t.interps, t.closes_type_args, t.rewritten))
    return repr(rows).encode("utf-8", "surrogatepass")


def _key(toks, start: str, parser_key: str) -> Optional[str]:
    text = _token_text(toks)
    if text is None:
        return None
    digest = hashlib.blake2b(digest_size=24)
    for part in (code_key().encode(), parser_key.encode("utf-8", "surrogatepass"), start.encode("utf-8", "surrogatepass")):
        digest.update(len(part).to_bytes(8, "little") + part)
    digest.update(text)
    return digest.hexdigest()


class _TreePickler(pickle.Pickler):
    """Pickles a tree with each token written as its index in the caller's token list (a persistent id)."""
    def __init__(self, stream, toks):
        super().__init__(stream, protocol=5)
        self.toks = toks
        self.index = {id(t): i for i, t in enumerate(toks)}

    def persistent_id(self, obj):
        if type(obj) is Token:
            i = self.index.get(id(obj))
            if i is None or self.toks[i] is not obj:
                raise _Uncacheable("a leaf that is not one of the caller's tokens")
            return i
        return None


class _TreeUnpickler(pickle.Unpickler):
    """Rebuilds a pickled tree around the caller's tokens. It loads no class: a cached parse is tuples, lists, strings
    and token indices, and nothing in the cache can make it run code."""
    def __init__(self, stream, toks):
        super().__init__(stream)
        self.toks = toks

    def persistent_load(self, pid):
        if type(pid) is not int or pid < 0:
            raise ValueError("a token index that is not one")
        return self.toks[pid]

    def find_class(self, module, name):
        raise pickle.UnpicklingError("a cached parse names no class")


class _Uncacheable(Exception):
    pass


def encode_tree(tree, toks) -> Optional[bytes]:
    """The tree with each leaf replaced by its index in `toks`, as bytes; None when it cannot be cached: a leaf that
    is not one of the caller's tokens, a node that is not a (name, list) pair, a node or list met twice, or a tree too
    deep to write."""
    index = {id(t): i for i, t in enumerate(toks)}
    seen = set()
    stack = [tree]
    while stack:
        n = stack.pop()
        if type(n) is tuple:
            if len(n) != 2 or type(n[0]) is not str or type(n[1]) is not list or id(n) in seen or id(n[1]) in seen:
                return None
            seen.add(id(n))
            seen.add(id(n[1]))
            stack.extend(n[1])
        else:
            i = index.get(id(n))
            if i is None or toks[i] is not n:
                return None
    stream = io.BytesIO()
    try:
        _TreePickler(stream, toks).dump(tree)
    except (_Uncacheable, RecursionError, pickle.PicklingError):
        return None
    return stream.getvalue()


def decode_tree(blob: bytes, toks):
    """The tree `encode_tree` encoded, rebuilt around `toks` with fresh nodes; ValueError when the blob is not one."""
    try:
        root = _TreeUnpickler(io.BytesIO(blob), toks).load()
    except Exception as e:  # noqa: BLE001  (any damage to an entry is a miss)
        raise ValueError(f"not a cached parse: {e}") from e
    if type(root) is not tuple or len(root) != 2 or type(root[0]) is not str or type(root[1]) is not list:
        raise ValueError("not a cached parse: its root is not a node")
    return root


def _memo_put(key: str, blob: bytes) -> None:
    old = _memo.pop(key, None)
    if old is not None:
        _memo_bytes[0] -= len(old)
    _memo[key] = blob
    _memo_bytes[0] += len(blob)
    while _memo_bytes[0] > _MEMO_LIMIT and _memo:
        _, dropped = _memo.popitem(last=False)
        _memo_bytes[0] -= len(dropped)


def _disk_path(key: str) -> Optional[str]:
    d = cache_dir()
    return None if d is None else os.path.join(d, key[:2], key[2:])


def _disk_get(key: str) -> Optional[bytes]:
    path = _disk_path(key)
    if path is None:
        return None
    try:
        with open(path, "rb") as f:
            data = f.read()
    except OSError:
        return None
    check, blob = data[:32], data[32:]
    if len(check) != 32 or hashlib.blake2b(blob, digest_size=32).digest() != check:
        return None
    try:
        os.utime(path)                      # used now: the bound removes the entries used longest ago first
    except OSError:
        pass
    return blob


def cache_limit() -> int:
    """The most bytes the on-disk cache keeps for one version of the parsing code: FORTIS_PARSE_CACHE_MAX_MB, else
    512 MB."""
    try:
        return max(0, int(os.environ.get(CACHE_LIMIT_ENV, "512"))) * 1024 * 1024
    except ValueError:
        return 512 * 1024 * 1024


def bound_cache(folder: Optional[str] = None, limit: Optional[int] = None) -> int:
    """Hold one version's entries to the limit: when they exceed it, remove those used longest ago (a hit marks an
    entry used) until they fill three quarters of it. Returns the bytes kept. Many processes may do this at once: an
    entry already removed, or removed while it is read, is only a miss."""
    folder = folder or cache_dir()
    limit = cache_limit() if limit is None else limit
    if folder is None:
        return 0
    entries = []
    try:
        subs = list(os.scandir(folder))
    except OSError:
        return 0
    for sub in subs:
        if not sub.is_dir(follow_symlinks=False):
            continue
        try:
            for e in os.scandir(sub.path):
                if e.name.startswith(".tmp-"):
                    continue
                try:
                    st = e.stat(follow_symlinks=False)
                except OSError:
                    continue
                entries.append((st.st_mtime_ns, e.path, st.st_size))
        except OSError:
            continue
    total = sum(size for _, _, size in entries)
    if total <= limit:
        return total
    entries.sort()
    target = limit * 3 // 4
    for _, path, size in entries:
        if total <= target:
            break
        try:
            os.unlink(path)
            total -= size
        except OSError:
            pass
    return total


def _prune_versions(root: str, keep: str) -> None:
    """A new version of the parsing code makes every older version's entries unreachable: remove them."""
    import shutil
    try:
        others = [e for e in os.listdir(root) if e != keep and len(e) == 24]
    except OSError:
        return
    for e in others:
        shutil.rmtree(os.path.join(root, e), ignore_errors=True)


def _disk_put(key: str, blob: bytes) -> None:
    path = _disk_path(key)
    if path is None:
        return
    folder = os.path.dirname(path)
    tmp = None
    try:
        version = os.path.dirname(folder)
        if not os.path.isdir(version):
            os.makedirs(version, exist_ok=True)
            _prune_versions(os.path.dirname(version), os.path.basename(version))
        os.makedirs(folder, exist_ok=True)
        import tempfile
        fd, tmp = tempfile.mkstemp(dir=folder, prefix=".tmp-")
        with os.fdopen(fd, "wb") as f:
            f.write(hashlib.blake2b(blob, digest_size=32).digest() + blob)
        os.replace(tmp, path)
        tmp = None
        STATS["stored"] += 1
        if key.startswith("00"):
            bound_cache(version)              # one write in 256, whichever process makes it, holds the cache to its limit
    except OSError:
        pass                                # a cache that cannot be written is only slower
    finally:
        if tmp is not None:
            try:
                os.unlink(tmp)
            except OSError:
                pass


def same_tree(a, b) -> bool:
    """Whether two parse trees are the same: equal names, equal shapes and the very same token objects."""
    stack = [(a, b)]
    while stack:
        x, y = stack.pop()
        if type(x) is tuple:
            if type(y) is not tuple or len(x) != len(y) or x[0] != y[0] or type(x[1]) is not type(y[1]) or len(x[1]) != len(y[1]):
                return False
            stack.extend(zip(x[1], y[1]))
        elif x is not y:
            return False
    return True


GRAMMAR_FILE = os.path.join(_HERE, "..", "..", "reference", "grammar", "fortis.ebnf")


def generated_parse(parser_class, toks, start: str = "module", written: bool = False):
    """`parser_class(toks).parse(start)` (the generated parser, conformance/generated/fortis_parser.py) through the
    cache, keyed by the generated module's file and the grammar file its head-body scan reads; its list literals read
    as `List.of(...)` unless `written` (`list_literals`)."""
    module = sys.modules[parser_class.__module__]
    key = f"generated:{parser_class.__qualname__}:" + file_key(module.__file__, GRAMMAR_FILE)
    tree = cached_parse(toks, start, key, lambda: parser_class(toks).parse(start))
    if written:
        return tree
    return list_literals(tree, toks, lambda again: cached_parse(again, start, key, lambda: parser_class(again).parse(start)), start)


GENERATED_FILE = os.path.join(_HERE, "..", "generated", "fortis_parser.py")


def generated_module_parse(toks, start: str = "module", written: bool = False):
    """`generated_parse` of the generated parser's FortisParser (conformance.generated.fortis_parser), under the same
    key, importing that module only when the cache misses: a hit needs no parser, and the module's tables cost 20 ms
    to import (D-2238)."""
    def parse(these):
        def fresh():
            from conformance.generated.fortis_parser import FortisParser
            return FortisParser(these).parse(start)
        return cached_parse(these, start, "generated:FortisParser:" + file_key(GENERATED_FILE, GRAMMAR_FILE), fresh)
    tree = parse(toks)
    return tree if written else list_literals(tree, toks, parse, start)


# ---------------------------------------------------------------- list and map literals (LR 6.2, X-1379, X-1415)
LIST_LITERALS = ("listLit", "constListLit")
# The module alias under which a literal's call names the standard `List`, whatever the module declares or imports as
# `List` (the owner's decision of 9 December 2026): `$` begins no name a source can write (LR 3.1), so no declaration,
# binding or import of the module can take or hide it. A module that needs it imports `fortis.prelude` under it, an
# import the source does not write and the unused-import lint does not judge (names.py ELABORATED_IMPORTS).
STANDARD_ALIAS = "$prelude"
STANDARD_MODULE = ("fortis", "prelude")


def _lone_token(node) -> Optional[Token]:
    """The token of a node that is one token under single-child nodes, or None."""
    while type(node) is tuple and len(node[1]) == 1:
        node = node[1][0]
    return node if isinstance(node, Token) else None


def list_literal_brackets(tree) -> Dict[int, str]:
    """The tokens of every list and map literal in `tree`, at any depth, by id, with the part each plays: a list's
    "open" `[` and "close" `]`; a map literal's "map" `[` (`[:]`'s "empty" one, whose "drop" `:` is no token of the
    call), each "entry" `:` between a key and its value, each "next" `,` between two entries, a "last" `,` after the
    last entry, and its "end" `]` (a "close" one after a "last" `,` or in `[:]`). A "key" is a key written as one
    lower-case name, a token of the call as written, which the reading marks (`Token.rewritten`) so that an E-NAM-001
    for it says that a key is a value (X-1415 rule 6). LR 6.2, X-1379 and X-1415."""
    found: Dict[int, str] = {}
    stack = [tree]
    while stack:
        n = stack.pop()
        if type(n) is not tuple:
            continue
        kids = n[1]
        if n[0] in LIST_LITERALS and kids and isinstance(kids[0], Token) and isinstance(kids[-1], Token):
            inner = kids[1:-1]
            if not any(isinstance(k, Token) and k.text == ":" for k in inner):
                found[id(kids[0])] = "open"
                found[id(kids[-1])] = "close"
            elif len(inner) == 1:
                found[id(kids[0])] = "empty"
                found[id(inner[0])] = "drop"
                found[id(kids[-1])] = "close"
            else:
                found[id(kids[0])] = "map"
                for i, k in enumerate(inner):
                    if isinstance(k, Token) and k.text == ":":
                        found[id(k)] = "entry"
                        key = _lone_token(inner[i - 1]) if i > 0 else None
                        if key is not None and key.kind == "LOWER":
                            found[id(key)] = "key"            # a key written as a name: an E-NAM-001 says a key is a value
                    elif isinstance(k, Token) and k.text == ",":
                        found[id(k)] = "last" if i == len(inner) - 1 else "next"
                found[id(kids[-1])] = "close" if found.get(id(inner[-1])) == "last" else "end"
        stack.extend(k for k in kids if type(k) is tuple)
    return found


# each part of a literal written as the call: (kind, text) of every token at its place (`list_literal_brackets`)
_CALL = {
    "open": (("LOWER", STANDARD_ALIAS), ("PUNCT", "."), ("UPPER", "List"), ("PUNCT", "."), ("LOWER", "of"), ("PUNCT", "(")),
    "map": (("LOWER", STANDARD_ALIAS), ("PUNCT", "."), ("UPPER", "Map"), ("PUNCT", "."), ("LOWER", "of"), ("PUNCT", "("), ("PUNCT", "(")),
    "empty": (("LOWER", STANDARD_ALIAS), ("PUNCT", "."), ("UPPER", "Map"), ("PUNCT", "."), ("LOWER", "of"), ("PUNCT", "(")),
    "drop": (),
    "entry": (("PUNCT", ","),),
    "next": (("PUNCT", ")"), ("PUNCT", ","), ("PUNCT", "(")),
    "last": (("PUNCT", ")"), ("PUNCT", ",")),
    "end": (("PUNCT", ")"), ("PUNCT", ")")),
    "close": (("PUNCT", ")"),),
}


def list_literal_tokens(toks, brackets: Dict[int, str]) -> List[Token]:
    """`toks` with each list literal written as the call it means, `[` as `$prelude . List . of (` and `]` as `)`, and
    each map literal as `$prelude . Map . of ( ( k , v ) , ( k , v ) )`, its `:` between a key and its value as `,`
    (X-1415): every new token at the place of the token it stands for, so a record about the call is at the
    literal's bracket and one about an entry at the entry."""
    out: List[Token] = []
    for t in toks:
        role = brackets.get(id(t))
        if role is None:
            out.append(t)
        elif role == "key":
            marked = copy.copy(t)
            marked.rewritten = "map key"
            out.append(marked)
        else:
            out.extend(Token(kind, text, t.line, t.col) for kind, text in _CALL[role])
    return out


def needs_standard_alias(tree, toks, brackets) -> bool:
    """Whether a module's scope needs the standard alias: it holds a list literal, or a `[` where an expression is
    parsed apart and read in the module's scope, a string's, template's or fenced block's hole or a kit head's body."""
    if brackets:
        return True
    for t in toks:
        if t.kind == "STR" and any("[" in src for src, _, _ in t.interps):
            return True
        if t.kind in ("TEMPLATE", "BLOCK") and "${" in t.text and "[" in t.text[t.text.index("${"):]:
            return True
    stack = [tree]
    while stack:
        n = stack.pop()
        if type(n) is not tuple:
            continue
        if n[0] == "headBody" and any(isinstance(k, Token) and k.text == "[" for k in n[1]):
            return True
        stack.extend(k for k in n[1] if type(k) is tuple)
    return False


def with_standard_import(toks) -> List[Token]:
    """A module's tokens with `import fortis.prelude as $prelude` first, at the module's first place."""
    at = 0
    while at < len(toks) and toks[at].kind == "NL":
        at += 1
    words = [("KW", "import"), ("LOWER", STANDARD_MODULE[0]), ("PUNCT", "."), ("LOWER", STANDARD_MODULE[1]), ("KW", "as"),
             ("LOWER", STANDARD_ALIAS), ("NL", "\n")]
    return list(toks[:at]) + [Token(kind, text, 1, 1) for kind, text in words] + list(toks[at:])


def list_literals(tree, toks, parse, start: str = "module"):
    """`tree`, or, when it holds a list or map literal or an `if let`, the tree `parse` gives for the same tokens with
    each written as what it means: `[a, move b]` is `List.of(a, move b)` of the standard `List` (LR 6.2, X-1379),
    `[k: v]` is `Map.of((k, v))` of the standard `Map` and `[:]` is `Map.of()` (X-1415), and
    `if let present(x) = e { … }` is `match e { present(x) => { … } null => {} }` (LR 5.2, 5.3, X-1414; `if_let_tokens`),
    so the checkers and the interpreter see exactly what `List.of` and `match` give, their types, markers, effects and
    records. A module that needs it imports the standard alias first (`needs_standard_alias`). A literal is a primary
    expression or a constant term, and so is the call, and an `if let` a statement or a primary expression, and so is
    the match, so the tokens always parse. fortis-syntax's `read` is the same reading."""
    brackets = list_literal_brackets(tree)
    lets = if_let_nodes(tree)
    importing = start == "module" and needs_standard_alias(tree, toks, brackets)
    if not brackets and not lets and not importing:
        return tree
    again = if_let_tokens(toks, lets) if lets else toks
    again = list_literal_tokens(again, brackets)
    return parse(with_standard_import(again) if importing else again)


# ---------------------------------------------------------------- if let and while let (LR 5.2, 5.3, X-1414)
# `if let P = e`, `else if let P = e` and `while let P = e` are read as the `match` each means; the `match` token that
# reading writes carries the form written (`Token.rewritten`), which the checkers read: its pattern's record (E-MAT-006),
# its scrutinee's (E-TYP-040) and its messages name the written form. fortis-syntax's `iflets` is the same reading.
IF_LET_RULES = ("ifStmt", "ifExpr", "whileStmt")


def _tok(k, text: str) -> bool:
    return isinstance(k, Token) and k.text == text and k.kind in ("KW", "PUNCT")


def if_let_parts(node):
    """An `if` node's tests and its last part: ([(if, let or None, pattern or None, `=` or None, expr, block, else or
    None)], the `else`'s block or ifExpr node or None); a `while` node's ([(while, let, pattern, `=`, expr, block, None)],
    its label node or None)."""
    kids = node[1]
    tests, last, i = [], None, 0
    if node[0] == "whileStmt":
        label = kids[0] if not isinstance(kids[0], Token) else None
        i = 1 if label is not None else 0
    while i < len(kids):
        k = kids[i]
        if _tok(k, "if") or _tok(k, "while"):
            let = pat = eq = None
            if _tok(kids[i + 1], "let"):
                let, pat, eq = kids[i + 1], kids[i + 2], kids[i + 3]
                i += 3
            tests.append([k, let, pat, eq, kids[i + 1], kids[i + 2], None])
            i += 3
        elif _tok(k, "else"):
            tests[-1][6] = k
            if not _tok(kids[i + 1], "if"):
                last = kids[i + 1]
                i += 2
            else:
                i += 1
        else:
            i += 1
    return tests, (label if node[0] == "whileStmt" else last)


def _let_head(node) -> bool:
    """Whether an ifExpr node's first test is an `if let`."""
    return type(node) is tuple and node[0] == "ifExpr" and len(node[1]) > 1 and _tok(node[1][1], "let")


def if_let_nodes(tree) -> Dict[int, tuple]:
    """The nodes the reading writes again, by the id of their first token: each `if` statement with an `if let` test,
    each `while let`, each `if let` expression, and each `if` expression whose `else` is an `if let` expression (it
    gives the match from a block of its own)."""
    found: Dict[int, tuple] = {}
    stack = [tree]
    while stack:
        n = stack.pop()
        if type(n) is not tuple:
            continue
        kids = n[1]
        if n[0] in IF_LET_RULES and any(_tok(k, "let") for k in kids) or n[0] == "ifExpr" and _let_head(kids[-1]):
            first = first_token(n)
            if first is not None:
                found[id(first)] = n
        stack.extend(k for k in kids if type(k) is tuple)
    return found


def _span(n):
    """The first and last tokens of a node."""
    if isinstance(n, Token):
        return n, n
    first, last = first_token(n), None
    stack = [n]
    while stack:
        x = stack.pop()
        if isinstance(x, Token):
            last = x
            break
        stack.extend(x[1])
    return first, last


def _moves_more_than_a_place(expr) -> bool:
    """Whether a test's expression begins with `move` and is more than `move place`, a consuming call (`move p.take()`)
    or an operator's operand (`move p ?? q`): the match writes it in parentheses, since `match move …` would read the
    `move` as the match's own and the rest as its scrutinee."""
    first = first_token(expr)
    if first is None or first.text != "move":
        return False
    e = expr
    while type(e) is tuple and len(e[1]) == 1 and type(e[1][0]) is tuple:
        e = e[1][0]
    return not (type(e) is tuple and e[0] == "markerExpr" and len(e[1]) == 2)


def if_let_tokens(toks, lets: Dict[int, tuple]) -> List[Token]:
    """`toks` with each node of `lets` written as the `match` it means (LR 5.2, 5.3; the table of X-1414):

        if let P = e { A } else { B }        match e { P => { A } null => { B } }
        if let P = e { A } else if c { B }   match e { P => { A } null => { if c { B } } }
        if c { A } else if let P = e { B }   if c { A } else { match e { P => { B } null => {} } }
        if let P = e { give a } else …       match e { P => { give a } null => … }   (an expression)
        l: while let P = e { A }             l: loop { match e { P => { A } null => { break } } }

    A test's expression that begins with `move` and is more than `move place` is written in parentheses
    (`_moves_more_than_a_place`). Every written token is kept, and every new one is at a written token's place: the
    `match` (marked with the form written, `Token.rewritten`) and a `loop` at the `if` or `while`, the match's `{` at `let`, `=>` at `=`, the `null`
    arm at the `else`, or at the `if` when there is none, and each closing brace at the last token it closes, so a
    record of the match lies on the text written."""
    index = {id(t): i for i, t in enumerate(toks)}
    out: List[Token] = []

    def new(kind, text, at, rewritten=None):
        t = Token(kind, text, at.line, at.col)
        if rewritten is not None:
            t.rewritten = rewritten
        out.append(t)

    def emit(lo: int, hi: int) -> None:
        i = lo
        while i <= hi:
            node = lets.get(id(toks[i]))
            if node is None:
                out.append(toks[i])
                i += 1
                continue
            write(node)
            i = index[id(_span(node)[1])] + 1

    def part(n) -> None:
        a, b = _span(n)
        emit(index[id(a)], index[id(b)])

    def arms(test, rest, closing, form) -> None:
        """`match e { P => B NL null => ` …, the rest written by `rest`, then `NL }`."""
        kw, let, pat, eq, cond, block, els = test
        new("KW", "match", kw, form)
        wrapped = _moves_more_than_a_place(cond)
        if wrapped:
            new("PUNCT", "(", _span(cond)[0], "paren")       # marked: a correction edits the test as written (D-2819)
        part(cond)
        if wrapped:
            new("PUNCT", ")", _span(cond)[1], "paren")
        new("PUNCT", "{", let)
        new("NL", "\n", let)
        part(pat)
        new("PUNCT", "=>", eq)
        part(block)
        new("NL", "\n", _span(block)[1])
        at = els or kw
        new("KW", "null", at)
        new("PUNCT", "=>", at)
        rest(at)
        new("NL", "\n", closing)
        new("PUNCT", "}", closing)

    def chain(tests, last, k: int, closing) -> None:
        """The tests from the `k`th on, with the `else` block `last`, as one statement."""
        test = tests[k]
        if test[1] is None:
            out.append(test[0])
            part(test[4])
            part(test[5])
            if k + 1 < len(tests):
                out.append(test[6])
                if tests[k + 1][1] is None:
                    chain(tests, last, k + 1, closing)
                else:
                    new("PUNCT", "{", tests[k + 1][0])
                    new("NL", "\n", tests[k + 1][0])
                    chain(tests, last, k + 1, closing)
                    new("NL", "\n", closing)
                    new("PUNCT", "}", closing)
            elif last is not None:
                out.append(test[6])
                part(last)
            return

        def rest(at):
            if k + 1 < len(tests):
                new("PUNCT", "{", tests[k + 1][0])
                new("NL", "\n", tests[k + 1][0])
                chain(tests, last, k + 1, closing)
                new("NL", "\n", closing)
                new("PUNCT", "}", closing)
            elif last is not None:
                part(last)
            else:
                new("PUNCT", "{", at)
                new("PUNCT", "}", at)
        arms(test, rest, closing, "if let")

    def write(node) -> None:
        closing = _span(node)[1]
        tests, last = if_let_parts(node)
        if node[0] == "whileStmt":
            if last is not None:
                a, b = _span(last)                       # the label, now the loop's
                out.extend(toks[index[id(a)]:index[id(b)] + 1])
            kw = tests[0][0]
            new("KW", "loop", kw)
            new("PUNCT", "{", kw)
            new("NL", "\n", kw)

            def stop(at):
                new("PUNCT", "{", kw)
                new("KW", "break", kw)
                new("PUNCT", "}", kw)
            arms(tests[0], stop, closing, "while let")
            new("NL", "\n", closing)
            new("PUNCT", "}", closing)
        elif node[0] == "ifStmt":
            chain(tests, last, 0, closing)
        elif tests[0][1] is not None:                    # an `if let` expression: its `else` is the `null` arm's
            arms(tests[0], lambda at: part(last), closing, "if let")
        else:                                            # `if c { … } else if let …`: the match is the else's value
            test = tests[0]
            out.append(test[0])
            part(test[4])
            part(test[5])
            out.append(test[6])
            new("PUNCT", "{", last[1][0])
            new("KW", "give", last[1][0])
            write(last)
            new("PUNCT", "}", closing)

    emit(0, len(toks) - 1)
    return out


def cached_parse(toks, start: str, parser_key: str, fresh):
    """`fresh()` (the parse of `toks` from `start`) through the cache: `parser_key` names the parser and its grammar.
    A hit is rebuilt around `toks`; a miss parses, and its tree is kept when it can be (encode_tree)."""
    key = _key(toks, start, parser_key)
    if key is None:
        STATS["uncached"] += 1
        return fresh()
    blob = _memo.get(key)
    if blob is not None:
        _memo.move_to_end(key)
    else:
        blob = _disk_get(key)
        if blob is not None:
            STATS["disk_hits"] += 1
            _memo_put(key, blob)
    if blob is not None:
        try:
            tree = decode_tree(blob, toks)
        except ValueError:
            tree = None
        if tree is not None:
            STATS["hits"] += 1
            if os.environ.get(VERIFY_ENV) == "1":
                again = fresh()
                if not same_tree(tree, again):
                    raise AssertionError(f"the parse cache's tree for {start} differs from a fresh parse")
            return tree
    STATS["misses"] += 1
    tree = fresh()                          # a failure raises here, and nothing is kept
    blob = encode_tree(tree, toks)
    if blob is not None:
        _memo_put(key, blob)
        _disk_put(key, blob)
    return tree


# ---------------------------------------------------------------- E-SYN-004 on the tree
_OPERATOR_LEVELS = {"outcomeExpr": "outcome", "coalesceExpr": "coalesce", "orExpr": "logical", "andExpr": "logical"}
_STOP = {"primaryExpr", "block", "argList", "headBody"}


def _families(node, found: Dict[str, Token], root: bool = True):
    """Collect the operator families used at the top level of one expression: an outcomeExpr
    with an operator, a coalesceExpr with `??`, an orExpr/andExpr with more than one operand.
    Does not descend into primaryExpr (parentheses, literals, nested expressions), blocks,
    argument lists or a nested expr (an index); each of those is checked on its own."""
    if isinstance(node, Token):
        return
    name, children = node
    if name in _STOP or (name == "expr" and not root):
        return
    fam = _OPERATOR_LEVELS.get(name)
    if fam:
        ops = [c for c in children if isinstance(c, Token) and (
            (fam == "outcome" and c.text in ("or", "catch")) or (fam == "coalesce" and c.text == "??")
            or (fam == "logical" and c.text in ("||", "&&")))]
        if ops and fam not in found:
            found[fam] = ops[0]
    for c in children:
        _families(c, found, False)


def first_token(tree):
    if isinstance(tree, Token):
        return tree
    for c in tree[1]:
        t = first_token(c)
        if t is not None:
            return t
    return None


# LR 8.1: the single-word modifiers in their canonical order (the grammar's `modifiers` reads them in any order)
MODIFIER_ORDER = ("trusted", "pure", "noalloc", "async", "try", "recovers", "coercion")   # `coercion` last, directly before `func` (8.5, X-1413)


def check_modifier_order(tree):
    """LR 8.1 (D-59.4): the first `modifiers` whose single-word modifiers are out of the canonical order or written
    twice. Returns (the first word out of place, the first word, the last word, the words in canonical order, whether
    that word is written twice) or None; fortis-syntax's `modifier_order` is the same rule."""
    if isinstance(tree, Token):
        return None
    name, children = tree
    if name == "modifiers":
        words = [c for c in children if isinstance(c, Token) and c.text in MODIFIER_ORDER]
        for prev, word in zip(words, words[1:]):
            if MODIFIER_ORDER.index(word.text) <= MODIFIER_ORDER.index(prev.text):
                canonical = " ".join(m for m in MODIFIER_ORDER if any(w.text == m for w in words))
                return word, words[0], words[-1], canonical, word.text == prev.text or any(w.text == word.text for w in words[:words.index(word)])
        return None
    for c in children:
        bad = check_modifier_order(c)
        if bad is not None:
            return bad
    return None


def check_operator_mixing(tree):
    """LR 5.6: outcome operators, `??` and `||`/`&&` may not be mixed in one unparenthesised
    expression. Returns (second family's operator token, first token of the expression) or None."""
    if isinstance(tree, Token):
        return None
    name, children = tree
    if name == "expr":
        found: Dict[str, Token] = {}
        _families(tree, found)
        if len(found) > 1:
            toks = sorted(found.values(), key=lambda t: (t.line, t.col))
            return toks[1], first_token(tree)
    for c in children:
        bad = check_operator_mixing(c)
        if bad is not None:
            return bad
    return None


def find_suspend_or_outcome(tree):
    """LANG-03-06 for interpolations: an `await` or an outcome operator anywhere in the parsed
    expression (keyword-named members such as `c.await()` are memberName nodes and do not count).
    Returns the offending token or None."""
    if isinstance(tree, Token):
        return None
    name, children = tree
    if name == "lambda":
        return None                   # a closure body is not evaluated by the interpolation (LR 8.2)
    if name == "unaryExpr" and children and isinstance(children[0], Token) and children[0].kind == "KW" and children[0].text == "await":
        return children[0]
    if name == "outcomeExpr" and len(children) > 1:
        return next(c for c in children if isinstance(c, Token))
    for c in children:
        bad = find_suspend_or_outcome(c)
        if bad is not None:
            return bad
    return None
