"""The `regex` binding (Language Reference 16.2; X-145, X-1405): a block's pattern checked with its module, its named
groups given as the fields of `C`, and its elaboration into ordinary core code that calls `Regex`'s private
`fortisRegexBlock`, which only the binding's generated code may call (its provenance mark, 3.8).

Both checkers take the same steps in the same order and stop a block at its first record (fortis-types `regex.rs`):
the holes, each typed alone (E-SYN-013, then E-EMB-004 for a fallible, suspending or not Displayable value); the
pattern, by the engine both toolchains share in each language (interpreter/patterns.py: E-EMB-002 and E-EMB-003 at
the character); then `C`, from the expected type or the groups (E-EMB-004). The interpreter runs the elaboration;
the Python checker types the holes and the result, and the Rust checker types the elaboration itself as well.
"""
from __future__ import annotations

import re

RULE = "LANG-16-02"
CONTEXT = "regex block"


def check_block(typer, node, token, env, expected):
    # A rejected block has no elaboration: keep the holes' records, drop their speculative ownership state (as
    # checker/html.py's check_block does).
    import copy
    from checker.types import Unknown
    saved = (typer.own.copy(), list(typer.in_flight), list(typer.handing),
             typer.facts.copy(), list(typer.carried), list(typer.temporary_borrows))
    drops = copy.deepcopy(typer.drops)
    before = len(typer.records)
    result = _check_block(typer, node, token, env, expected)
    if isinstance(result, Unknown) or any(r["code"].startswith("E-EMB-") for r in typer.records[before:]):
        (typer.own, typer.in_flight, typer.handing, typer.facts,
         typer.carried, typer.temporary_borrows) = saved
        if typer.drops is not None:
            typer.drops.clear()
            typer.drops.update(drops)
    return result


def positions_of(block, token):
    """One source position per pattern item (a scalar, or a hole at its opener), then one past the text."""
    positions, cursor = [], 0
    mark = re.match(r"`+[a-z_][A-Za-z0-9_]*(\$*)", token.text)[1]
    mark_len = len(mark) or 1
    for k, seg in enumerate(block.segments):
        positions.extend(block.positions[cursor:cursor + len(seg)])
        cursor += len(seg)
        if k < len(block.holes):
            positions.append(block.positions[cursor])
            cursor += mark_len + 2 + len(block.holes[k][0])
    positions.append(block.positions[-1] if block.positions else (token.line, token.col))
    return positions


def is_core(typer, t, name):
    from checker.types import Named
    from checker.literals import strip
    t = strip(t)
    if not isinstance(t, Named) or t.name != name or t.args:
        return False
    d = typer.decl_of(t)
    return d is None and not t.package or d is not None and d.module == "fortis.prelude"


def int_bounds(t):
    """The declared interval of an integer type, or None (fortis-types `int_bounds`)."""
    from checker.types import INT_TYPES, Named, Refined
    if isinstance(t, Refined) and t.kind == "range" and not t.base.package and t.base.name in INT_TYPES:
        lo, hi = INT_TYPES[t.base.name]
        return (lo if t.lo is None else t.lo, hi if t.hi is None else t.hi)
    if isinstance(t, Named) and not t.package and not t.args and t.name in INT_TYPES:
        return INT_TYPES[t.name]
    return None


def field_problem(typer, field_type, optional, digits):
    """Why a field cannot hold its group, or None: ("emb", why) for E-EMB-004, ("ref", most) for an integer type that
    does not admit every number the group's digits spell (E-REF-001). A field is a `String` or, for a group of one to
    18 ASCII digits, an integer type; optional (`T?`) when the group can be left out of a match."""
    from checker.types import OptionalT
    from checker.literals import strip
    t = strip(field_type)
    inner = strip(t.inner) if isinstance(t, OptionalT) else t
    if is_core(typer, inner, "String"):
        if optional and inner is t:
            return ("emb", "is a `String`, but the group can be left out of a match: make it `String?`")
        return None
    bounds = int_bounds(inner)
    if bounds is None:
        return ("emb", f"has type {t.show()}: a group's field is a `String`, or an integer type for a group of digits")
    if optional and inner is t:
        return ("emb", f"is {inner.show()}, but the group can be left out of a match: make it `{inner.show()}?`")
    if digits is None:
        return ("emb", f"has type {inner.show()}, but the group can match text other than one to 18 ASCII digits: make it a `String`")
    most = 10 ** digits - 1
    if bounds[0] > 0 or bounds[1] < most:
        return ("ref", most)
    return None


def _check_block(typer, node, token, env, expected):
    import copy
    import os
    import lexer
    from checker.types import Named, OptionalT, RecordT, Unknown
    from checker.literals import strip
    from interpreter import patterns
    block = lexer.scan_block(token.text, line=token.line, col=token.col)

    def record(code, message, line, col, **fields):
        typer.rec(code, message, RULE, lexer.Token("BLOCK", token.text, line, col), {"binding": "regex", "context": CONTEXT, **fields})

    expressions = []
    for k, (source, line, col) in enumerate(block.holes):
        try:
            expression = typer.dc.lib.rec.parse(typer.hole_tokens(token, k, source), "expr")
        except Exception:
            typer.rec("E-SYN-013", "a block hole must contain one complete Fortis expression", "LANG-03-06", lexer.Token("BLOCK", source, line, col), {"expected_tokens": ["one Fortis expression"], "found_token": source})
            return Unknown("malformed block hole")
        # each hole is judged alone; the function's other summary facts are kept (as for html)
        effects_before = copy.deepcopy(typer.eff)
        for effect in list(typer.eff.effects):
            typer.eff.remove(effect)
        typ = typer.infer(expression, env)
        bad = set(typer.eff.effects) & {"fail", "suspend"}
        for effect in bad:
            typer.eff.remove(effect)
        typer.eff.imports(effects_before)
        typer.eff.sites.update(effects_before.sites)
        if bad:
            record("E-EMB-004", "a block hole is infallible and non-suspending", line, col, field="", group="")
            return Unknown("block hole effects")
        if not isinstance(strip(typ), Unknown) and typer.bound_holds(strip(typ), Named("Displayable")) is False:
            record("E-EMB-004", f"a regex hole is matched as its display text, and {strip(typ).show()} is not Displayable", line, col, field="", group="")
            return Unknown("block hole type")
        expressions.append(expression)
    positions = positions_of(block, token)
    items = []
    for k, seg in enumerate(block.segments):
        items.extend(seg)
        if k < len(block.holes):
            items.append(k)
    try:
        analysis = patterns.check(items, frozenset(lexer.KEYWORDS))
    except patterns.PatternError as e:
        line, col = (token.line, token.col) if e.offset is None else positions[min(e.offset, len(positions) - 1)]
        record(e.code, e.message, line, col, construct=e.construct)
        return Unknown("invalid pattern")
    groups = analysis.groups
    # C: from the expected type, else the groups (16.2)
    from checker.types import TypeParam
    want = strip(expected) if expected is not None else None
    while isinstance(want, OptionalT):
        want = strip(want.inner)
    if want is None or isinstance(want, (Unknown, TypeParam)):
        target = ("record", tuple((name, OptionalT(Named("String")) if optional else Named("String")) for name, optional, _ in groups)) if groups else ("void",)
    else:
        d = typer.decl_of(want) if isinstance(want, Named) else None
        if d is None or d.module != "fortis.regex" or d.name != "Regex" or len(want.args) != 1:
            record("E-EMB-004", f"a regex block is a Regex[C], not {want.show()}", token.line, token.col, field="", group="")
            return Unknown("block expected type")
        k_type = strip(want.args[0])
        if k_type == Named("Void"):
            fields, owner, target = [], "Void", ("void",)
        elif isinstance(k_type, RecordT):
            fields, owner, target = list(k_type.fields), "the record", ("record", tuple(k_type.fields))
        else:
            kd = typer.decl_of(k_type) if isinstance(k_type, Named) else None
            if kd is None or kd.kind != "class" or kd.module != typer.module or kd.type_params or getattr(k_type, "args", ()):
                record("E-EMB-004", f"a regex block's groups are a record, or a class declared in this module; {k_type.show()} is neither", token.line, token.col, field="", group="")
                return Unknown("block expected type")
            fields, owner, target = [(name, f[0]) for name, f in kd.fields.items()], kd.name, ("class", kd)
        by_name = dict(fields)
        for name, optional, digits in groups:
            if name not in by_name:
                record("E-EMB-004", f"{owner} has no field `{name}` for the group `{name}`: add the field `{name}: String{'?' if optional else ''}`", token.line, token.col, field=name, group=name)
                return Unknown("block groups")
            problem = field_problem(typer, by_name[name], optional, digits)
            if problem is not None and problem[0] == "emb":
                record("E-EMB-004", f"the field `{name}` of {owner} {problem[1]}", token.line, token.col, field=name, group=name)
                return Unknown("block groups")
            if problem is not None:
                most = problem[1]
                shown = strip(by_name[name])
                shown = strip(shown.inner) if isinstance(shown, OptionalT) else shown
                line, col = positions[analysis.at[name]]
                typer.rec("E-REF-001", f"the group `{name}` spells a number from 0 to {most}, which {shown.show()} does not admit: widen the field to Int<0..{most}>, or narrow the number after matching",
                          "LANG-06-02", lexer.Token("BLOCK", token.text, line, col),
                          {"required_range": shown.show(), "proved_interval": f"[0, {most}]", "widening_point": "", "group": name})
                typer.records[-1]["status"] = "violated"
                return Unknown("block groups")
        named = {name for name, _, _ in groups}
        extra = sorted(name for name, _ in fields if name not in named)
        if extra:
            record("E-EMB-004", f"the field `{extra[0]}` of {owner} names no group of the pattern", token.line, token.col, field=extra[0], group="")
            return Unknown("block groups")
    if target[0] == "void":
        c_type = Named("Void")
    elif target[0] == "record":
        c_type = RecordT(target[1])
    else:
        c_type = target[1].as_named()
    regex_decl = next((d for d in typer.dc.table.decls.values() if d.name == "Regex" and d.module == "fortis.regex"), None)
    origin = regex_decl.module if regex_decl is not None else "fortis.regex"
    result = Named("Regex", (c_type,), origin=origin)
    expansion = elaborate(typer, token, block, groups, target, expressions)
    from checker import html
    html.EXPANSIONS[(os.path.abspath(typer.dc.file), token.line, token.col, token.text)] = expansion
    typer.eff.add("alloc", "proved", token)
    return result


def fortis_string(value: str) -> str:
    from checker.html import string_literal
    return string_literal(value)


def type_text(t) -> str:
    """A field's type as source spells it: `String`, an integer type with its refinement, or an optional of one."""
    from checker.types import OptionalT
    from checker.literals import strip
    t = strip(t)
    if isinstance(t, OptionalT):
        return type_text(t.inner) + "?"
    return t.show()


def c_text(target, groups):
    if target[0] == "void":
        return "Void"
    if target[0] == "record":
        return "{ " + ", ".join(f"{name}: {type_text(t)}" for name, t in target[1]) + " }"
    return target[1].name


def is_integer_field(t) -> bool:
    from checker.types import OptionalT
    from checker.literals import strip
    t = strip(t)
    return int_bounds(strip(t.inner) if isinstance(t, OptionalT) else t) is not None


def optional_type(t) -> bool:
    from checker.types import OptionalT
    from checker.literals import strip
    return isinstance(strip(t), OptionalT)


def elaboration_text(token_pattern, target, groups, holes):
    """The block's core code, with `regexHoleSiteK` where hole K's expression goes (fortis-types `regex_core`)."""
    c = c_text(target, groups)
    texts = ", ".join(f"Regex[Void].fortisText((regexHoleSite{k}))" for k in range(holes))
    index = {name: k + 1 for k, (name, _, _) in enumerate(groups)}
    if target[0] == "void":
        build = "pure fn(regexText: StringView, regexAt: ListView[Int]) Void {}"
    else:
        fields = target[1] if target[0] == "record" else [(name, ft) for name, (ft, *_rest) in target[1].fields.items()]
        parts = []
        for name, t in fields:
            call = ("fortisOptionalDigits" if optional_type(t) else "fortisDigits") if is_integer_field(t) else ("fortisOptionalGroup" if optional_type(t) else "fortisGroup")
            parts.append(f"{name}: Regex[Void].{call}(regexText, regexAt, {index[name]})")
        value = ("{ " + ", ".join(parts) + " }") if target[0] == "record" else f"{target[1].name}({', '.join(parts)})"
        build = f"pure fn(regexText: StringView, regexAt: ListView[Int]) {c} => {value}"
    return f"Regex[{c}].fortisRegexBlock({token_pattern}, List[String].of({texts}), {build})"


def elaborate(typer, token, block, groups, target, expressions):
    """The block's elaboration as a parsed expression for the interpreter: generated tokens carry the binding's mark,
    library type names their module, and each hole's own expression stands where its site is."""
    import bindings
    import lexer
    pattern = "\\h".join(block.segments)
    text = elaboration_text(fortis_string(pattern), target, groups, len(block.holes))
    toks = [t for t in lexer.lex(text) if t.kind not in ("EOF", "NL")]
    out = []
    user_class = target[1].name if target[0] == "class" else None
    for t in toks:
        t.line, t.col = token.line, token.col
        if t.kind == "LOWER" and t.text.startswith("regexHoleSite"):
            k = int(t.text[len("regexHoleSite"):])
            out.extend(h for h in typer.hole_tokens(token, k, block.holes[k][0]) if h.kind not in ("EOF", "NL"))
            continue
        origin = None
        if t.kind == "UPPER" and t.text != user_class:
            origin = "fortis.regex" if t.text in ("Regex", "Found") else "fortis.prelude"
        bindings.mark(t, "regex", origin)
        out.append(t)
    out.append(lexer.Token("EOF", "", token.line, token.col))
    return typer.dc.lib.rec.parse(out, "expr")
