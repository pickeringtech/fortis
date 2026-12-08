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
        for fragments). Through the parse cache (`cached_parse`): a hit is the tree this method derives, around
        these very tokens."""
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
CACHE_SCHEMA = b"fortis-parse-cache 2"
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
    """Every field of every token, as one text; None when a token is not the lexer's plain Token (another type, or
    one carrying attributes beyond its fields), which is then parsed without the cache."""
    rows = []
    for t in toks:
        if type(t) is not Token or len(t.__dict__) != 6:
            return None
        rows.append((t.kind, t.text, t.line, t.col, t.interps, t.closes_type_args))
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


def generated_parse(parser_class, toks, start: str = "module"):
    """`parser_class(toks).parse(start)` (the generated parser, conformance/generated/fortis_parser.py) through the
    cache, keyed by the generated module's file and the grammar file its head-body scan reads."""
    module = sys.modules[parser_class.__module__]
    key = f"generated:{parser_class.__qualname__}:" + file_key(module.__file__, GRAMMAR_FILE)
    return cached_parse(toks, start, key, lambda: parser_class(toks).parse(start))


GENERATED_FILE = os.path.join(_HERE, "..", "generated", "fortis_parser.py")


def generated_module_parse(toks, start: str = "module"):
    """`generated_parse` of the generated parser's FortisParser (conformance.generated.fortis_parser), under the same
    key, importing that module only when the cache misses: a hit needs no parser, and the module's tables cost 20 ms
    to import (D-2238)."""
    def fresh():
        from conformance.generated.fortis_parser import FortisParser
        return FortisParser(toks).parse(start)
    return cached_parse(toks, start, "generated:FortisParser:" + file_key(GENERATED_FILE, GRAMMAR_FILE), fresh)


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
MODIFIER_ORDER = ("trusted", "pure", "noalloc", "async", "try", "recovers")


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
