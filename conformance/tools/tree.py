"""Parse-tree helpers over the (ruleName, children) trees of parser.py."""
from __future__ import annotations

from typing import Iterator, List, Optional

from lexer import Token


# These helpers run millions of times in one check or run: each is written as a plain loop (no generator chains, no
# helper calls per child), and gives exactly what its recursive definition gives (D-2231).
def is_node(x) -> bool:
    return isinstance(x, tuple)


def name(node) -> Optional[str]:
    return node[0] if isinstance(node, tuple) else None


def children(node) -> list:
    if not isinstance(node, tuple):
        return []
    raw = node[1]
    for c in raw:
        if isinstance(c, tuple) and c[0] == "inferredLambdaHead":
            break
    else:
        return raw                    # the common case: no checked lambda head to splice in
    head = next((c[1] for c in raw if name(c) == "inferredLambdaHead"), None)
    if head is None:
        return raw
    out = [c for c in raw if name(c) != "inferredLambdaHead"]
    at = next(i for i, c in enumerate(out) if isinstance(c, Token) and c.text == "fn") + 1
    out[at:at] = [c for c in children(head) if name(c) == "captureList" or isinstance(c, Token) and c.text in ("mut", "once")]
    return out


def walk(node) -> Iterator:
    """Pre-order over nodes (not tokens). A stack of the children lists' own iterators, so a list that grows while
    it is walked is walked to its end, as the recursive `for c in node[1]: yield from walk(c)` walks it."""
    if not isinstance(node, tuple):
        return
    yield node
    stack = [iter(node[1])]
    while stack:
        for c in stack[-1]:
            if isinstance(c, tuple):
                yield c
                stack.append(iter(c[1]))
                break
        else:
            stack.pop()


def find_all(node, rule: str) -> List:
    out = []
    if not isinstance(node, tuple):
        return out
    if node[0] == rule:
        out.append(node)
    stack = [iter(node[1])]
    while stack:
        for c in stack[-1]:
            if isinstance(c, tuple):
                if c[0] == rule:
                    out.append(c)
                stack.append(iter(c[1]))
                break
        else:
            stack.pop()
    return out


def child(node, rule: str):
    """The first direct child node of `rule`: unlike `find`, never one inside a nested construct (a lambda's own
    parameters, not those of a lambda in its body: D-34)."""
    return next((c for c in children(node) if is_node(c) and c[0] == rule), None)


def find(node, rule: str):
    """The first node of `rule` in pre-order (`walk`), the node itself included."""
    if not isinstance(node, tuple):
        return None
    if node[0] == rule:
        return node
    stack = [iter(node[1])]
    while stack:
        for c in stack[-1]:
            if isinstance(c, tuple):
                if c[0] == rule:
                    return c
                stack.append(iter(c[1]))
                break
        else:
            stack.pop()
    return None


def lambda_body(node):
    """A lambda's body: its `funcBody`, or, for an expression body written without a return type (LR 8.2, X-345), the
    same shape built from its `=>` and expression, so every reader of a body reads both forms alike."""
    fb = child(node, "funcBody") or child(node, "lambdaBlock")
    if fb is not None:
        return fb
    block = child(node, "block")
    if block is not None:
        return ("funcBody", [block])
    kids = children(node)
    arrow = next((i for i, k in enumerate(kids) if isinstance(k, Token) and k.text == "=>"), None)
    return ("funcBody", kids[arrow:]) if arrow is not None else None


def pun_name(arg) -> Optional[Token]:
    """The name of an argument written as a bare local name (`wanted`), which a call reads as `wanted: wanted` where a
    positional argument cannot stand: after a named argument, and in a class's generated constructor (LR 5.8, X-345)."""
    ks = children(arg)
    if len(ks) != 1 or name(ks[0]) not in ("expr", "constExpr"):
        return None
    ts = tokens(ks[0])
    return ts[0] if len(ts) == 1 and ts[0].kind == "LOWER" else None


ARITH_RULES = ("additiveExpr", "multiplicativeExpr", "shiftExpr")
WRAPPERS = ("expr", "outcomeExpr", "coalesceExpr", "orExpr", "andExpr", "bitOrExpr", "bitXorExpr", "bitAndExpr", "equalityExpr", "relationalExpr",
            "shiftExpr", "additiveExpr", "multiplicativeExpr", "asExpr", "unaryExpr", "postfixExpr")


def region_operators(node) -> set:
    """The operators of a checked region (6.4, X-345): the integer arithmetic an outcome operator's left operand is made
    of, through `+ - * / % << >>`, unary `-` and parentheses, and nothing else (not into a call's arguments, an index, a
    lambda or another operator). Empty when the left operand is not arithmetic. Positions are (line, column)."""
    out: set = set()

    def walk(n, top: bool) -> bool:
        if isinstance(n, Token):
            return False
        nm = name(n)
        kids = children(n)
        if nm in ARITH_RULES and len(kids) > 1:
            for i, k in enumerate(kids):
                if isinstance(k, Token):
                    out.add((k.line, k.col))
                else:
                    walk(k, False)
            return True
        if nm == "unaryExpr" and len(kids) == 2 and isinstance(kids[0], Token) and kids[0].text == "-":
            out.add((kids[0].line, kids[0].col))
            walk(kids[1], False)
            return True
        if nm == "primaryExpr" and len(kids) == 3 and isinstance(kids[0], Token) and kids[0].text == "(":
            return walk(kids[1], False)
        if nm == "postfixExpr" and len(kids) == 1:
            return walk(kids[0], top)
        if nm in WRAPPERS and len(kids) == 1:
            return walk(kids[0], top)
        return False

    walk(node, True)
    return out


def tokens(node) -> List[Token]:
    """Every token below `node` in order, skipping each `inferredLambdaHead` node below it."""
    if isinstance(node, Token):
        return [node]
    out: List[Token] = []
    if not isinstance(node, tuple):
        return out
    stack = [iter(node[1])]
    while stack:
        for c in stack[-1]:
            if isinstance(c, Token):
                out.append(c)
            elif isinstance(c, tuple) and c[0] != "inferredLambdaHead":
                stack.append(iter(c[1]))
                break
        else:
            stack.pop()
    return out


def first_tokens(node, k: int) -> List[Token]:
    """`tokens(node)[:k]`, without reading the tokens after the k-th."""
    if isinstance(node, Token):
        return [node] if k > 0 else []
    out: List[Token] = []
    if not isinstance(node, tuple) or k <= 0:
        return out
    stack = [iter(node[1])]
    while stack:
        for c in stack[-1]:
            if isinstance(c, Token):
                out.append(c)
                if len(out) == k:
                    return out
            elif isinstance(c, tuple) and c[0] != "inferredLambdaHead":
                stack.append(iter(c[1]))
                break
        else:
            stack.pop()
    return out


def first_of(node, rules) -> dict:
    """{rule: find(node, rule)} for each of `rules` that `find` finds, from one walk instead of one walk per rule.
    Valid while the tree does not change."""
    want = set(rules)
    out: dict = {}
    for n in walk(node):
        r = n[0]
        if r in want and r not in out:
            out[r] = n
            if len(out) == len(want):
                break
    return out


def direct_tokens(node) -> List[Token]:
    return [c for c in children(node) if isinstance(c, Token)]


def first_token(node) -> Optional[Token]:
    ts = tokens(node)
    return ts[0] if ts else None


DECL_KINDS = {"constDecl": "const", "typeDecl": "type", "classDecl": "class", "enumDecl": "enum", "errorDecl": "error",
              "interfaceDecl": "interface", "implementDecl": "implement", "extendDecl": "extend", "mixinDecl": "mixin", "contractDecl": "contract",
              "aspectDecl": "aspect", "observationDecl": "observation", "funcDecl": "func", "testDecl": "test",
              "propertyDecl": "property", "headBlock": "head"}


def declarations(module_tree) -> List[dict]:
    """[{kind, name, exported, node, token}] for every top-level declaration of a module tree."""
    out = []
    for decl in children(module_tree):
        if name(decl) != "declaration":
            continue
        exported = any(isinstance(c, Token) and c.text == "export" for c in children(decl))
        inner = next((c for c in children(decl) if is_node(c) and c[0] in DECL_KINDS), None)
        if inner is None:
            continue
        kind = DECL_KINDS[inner[0]]
        nm = None
        if kind == "func":
            head = find(inner, "funcHead")
            ts = direct_tokens(head)
            idx = next(i for i, t in enumerate(ts) if t.text == "func")
            nm = ts[idx + 1]
        elif kind in ("implement", "extend"):
            nm = None                 # an extension's members are extension names of its target, never module names (9.9)
        elif kind in ("test", "property"):
            nm = direct_tokens(inner)[1]
        elif kind == "head":
            ts = direct_tokens(inner)
            nm = next((t for t in ts if t.kind in ("UPPER", "LOWER")), None)
        else:
            ts = direct_tokens(inner)
            nm = next((t for t in ts if t.kind in ("UPPER", "LOWER")), None)
        uses = [c for c in children(decl) if is_node(c) and c[0] == "aspectUse"]
        out.append({"kind": kind, "name": nm.text if nm else None, "exported": exported, "node": inner, "token": nm, "aspects": uses})
        # Attachment has two fixed depths. Do not rescan every function body when
        # the checker asks for the module's declarations (including core modules).
        blocks = []
        for member in children(inner) if kind in ("class", "enum", "extend") else []:
            if name(member) == "enumMember": member = child(member, "classMember")
            if name(member) in ("classMember", "extendMember"): blocks.extend(c for c in children(member) if name(c) == "examplesBlock")
        blocks.extend(c for c in children(decl) if name(c) == "examplesBlock")
        for examples in blocks:
            for test in children(examples):
                if name(test) in ("testDecl", "propertyDecl"):
                    title = direct_tokens(test)[1]
                    out.append({"kind": DECL_KINDS[name(test)], "name": title.text, "exported": False,
                                "node": test, "token": title, "aspects": []})
    return out


def extension_names(node) -> set:
    """The names of an `extend` block's exported methods (LR 9.9; X-1403): what a braced import of its module may list."""
    out = set()
    for m in children(node):
        if name(m) != "extendMember" or not any(isinstance(c, Token) and c.text == "export" for c in children(m)):
            continue
        head = child(m, "funcHead")
        ts = direct_tokens(head) if head is not None else []
        at = next((i for i, t in enumerate(ts) if t.text == "func"), None)
        if at is not None and at + 1 < len(ts):
            out.add(ts[at + 1].text)
    return out


def imports(module_tree) -> List[dict]:
    """[{path: [segments], alias, members: [names] or None, token}]"""
    out = []
    for imp in children(module_tree):
        if name(imp) != "import":
            continue
        dotted = find(imp, "dottedPath")
        segs = [t.text for t in tokens(dotted) if t.text != "."]
        ts = direct_tokens(imp)
        alias = None
        members = None
        if any(t.text == "as" for t in ts):
            alias = ts[[t.text for t in ts].index("as") + 1].text
        il = find(imp, "identList")
        if il is not None:
            members = [t.text for t in tokens(il) if t.text != ","]
        out.append({"path": segs, "alias": alias, "members": members, "token": tokens(dotted)[0]})
    return out
