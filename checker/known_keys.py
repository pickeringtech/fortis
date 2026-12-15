"""The keys of `Map.of`, `OrderedMap.of` and `Set.of` that the checker can see (LR 6.7; X-1160, X-1400).

A key the checker can see is an integer literal (with or without a leading `-`), a text literal with no escape and no
interpolation, `true` or `false`, a `const` whose initialiser is one of these, or an enum variant without a payload
named with its type (`Status.Active`) or bare where the key type is that enum (`Active`; D-2584). Two such keys are the same key when their values are equal: integers by value,
text by its scalars. fortis-types' `known_keys.rs` judges them the same way.
"""
from typing import Callable, List, Optional, Tuple

from lexer import Token
from tree import children, name

# the operations whose arguments are judged, and whether each argument is a `(key, value)` entry (a map) or the key
# itself (a set)
BUILDERS = {"Map.of": True, "OrderedMap.of": True, "Set.of": False}


def peel(node):
    """The expression under single-child wrappers and parentheses."""
    while node is not None and not isinstance(node, Token):
        kids = children(node)
        if len(kids) == 1 and not isinstance(kids[0], Token):
            node = kids[0]
            continue
        if name(node) == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(" and kids[2].text == ")":
            node = kids[1]
            continue
        break
    return node


def entry_key(arg) -> Tuple[bool, object]:
    """(whether the argument is a tuple literal, the node of its first element). In a constant, a tuple of constants
    (`constTerm`, 5.1; X-1415) is one."""
    e = peel(arg)
    if e is not None and not isinstance(e, Token) and name(e) == "constTerm" and len(children(e)) > 3 and isinstance(children(e)[0], Token) and children(e)[0].text == "(":
        items = [c for c in children(e) if name(c) == "constExpr"]
        return True, items[0]
    if e is None or isinstance(e, Token) or name(e) != "tupleLit":
        return False, None
    items = [c for c in children(e) if not isinstance(c, Token)]
    return (True, items[0]) if items else (False, None)


def integer(text: str) -> Optional[int]:
    digits = text.replace("_", "")
    try:
        if digits[:2] in ("0x", "0X"):
            return int(digits[2:], 16)
        if digits[:2] in ("0b", "0B"):
            return int(digits[2:], 2)
        if digits[:2] in ("0o", "0O"):
            return int(digits[2:], 8)
        return int(digits, 10) if digits.isdigit() else None
    except ValueError:
        return None


def key_of_tokens(ts: List[Token], const: Callable[[str], Optional[list]], variant: Callable[[List[str]], Optional[str]],
                  seen: Tuple[str, ...] = ()) -> Optional[str]:
    """The canonical value of a key written as these tokens, or None when the checker cannot see it. `const(name)` gives
    the initialiser tokens of a `const` of that name (None when it names none); `variant(parts)` gives the canonical name
    of a payload-free enum variant written as `Variant` (bare, resolved by the key type), `Type.Variant` or
    `alias.Type.Variant` (None otherwise)."""
    ts = [t for t in ts if t.kind != "NL"]
    if len(ts) == 1:
        t = ts[0]
        if t.kind == "INT":
            v = integer(t.text)
            return None if v is None else f"int:{v}"
        if t.kind == "KW" and t.text in ("true", "false"):
            return f"bool:{t.text}"
        if t.kind == "STR" and t.text.startswith('"') and not t.text.startswith('"""') and len(t.text) >= 2:
            body = t.text[1:-1]
            if "\\" in body or "${" in body:
                return None
            return "text:" + body
        if t.kind == "UPPER":
            v = variant([t.text])                         # a bare variant, resolved by the key type (D-2584)
            return None if v is None else "variant:" + v
        if t.kind == "LOWER" and t.text not in seen:
            init = const(t.text)
            return None if init is None else key_of_tokens(init, const, variant, seen + (t.text,))
        return None
    if len(ts) == 2 and ts[0].text == "-" and ts[1].kind == "INT":
        v = integer(ts[1].text)
        return None if v is None else f"int:{-v}"
    if len(ts) in (3, 5) and all(t.text == "." for t in ts[1::2]):
        parts = [t.text for t in ts[::2]]
        if all(t.kind in ("UPPER", "LOWER") for t in ts[::2]):
            v = variant(parts)
            return None if v is None else "variant:" + v
        if len(ts) == 3 and ts[0].kind == "LOWER" and ts[2].kind == "LOWER":
            key = ts[0].text + "." + ts[2].text           # an imported module's `const`, `alias.name`
            if key not in seen:
                init = const(key)
                return None if init is None else key_of_tokens(init, const, variant, seen + (key,))
    return None

