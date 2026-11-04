"""Snapshot assertions, the module-level rules (LR 14, X-858): `expect value matches snapshot "name"` names its
snapshot with a plain literal of ASCII letters, digits, `-`, `_` and `.`, beginning with a letter or digit; a name
appears once in a module; and the assertion is refused in a `cases` table's body, a `property` and an attached
`examples` block, where every row or generated input would share one file (E-TST-003). The value's type is the
typer's rule (`Typer.snapshot_value`). The Rust frontend's twin is `fortis_types::snapshots`; the shared case table
`tests/cases/testing/snapshots.json` holds both to the same records."""
from tree import children, direct_tokens, is_node, name

PLACES = {"cases": "every row of a `cases` table would compare its text with one file",
          "property": "every generated input of a `property` would compare its text with one file",
          "examples": "an attached `examples` block shows its values beside the declaration, not in a snapshot file"}


def assertions(module_tree):
    """[(expectStmt node, name token, refused place or None)] for every snapshot assertion, in source order."""
    out = []

    def walk(node, place):
        n = name(node)
        if n == "examplesBlock":
            place = "examples"
        elif n == "propertyDecl" and place is None:
            place = "property"
        elif n == "testDecl" and place is None and any(t.text == "cases" for t in direct_tokens(node)):
            place = "cases"
        if n == "expectStmt":
            ts = direct_tokens(node)
            if [t.text for t in ts[-3:-1]] == ["matches", "snapshot"]:
                out.append((node, ts[-1], place))
        for c in children(node):
            if is_node(c):
                walk(c, place)

    walk(module_tree, None)
    return out


def literal_name(tok):
    """The name a snapshot literal spells, or None when it is not a plain literal (a raw string or interpolation)."""
    text = tok.text
    if not (text.startswith('"') and text.endswith('"')) or len(text) < 2:
        return None
    body = text[1:-1]
    return None if "\\" in body or "${" in body else body


def records(dc, module_tree):
    """The E-TST-003 records of one module."""
    from interpreter.snapshots import valid_name
    seen = {}
    for _, tok, place in assertions(module_tree):
        spelled = literal_name(tok)
        if place is not None:
            reason = f"a snapshot assertion is refused here: {PLACES[place]} (14)"
        elif spelled is None or not valid_name(spelled):
            reason = "a snapshot name is a plain literal of ASCII letters, digits, `-`, `_` and `.`, beginning with a letter or digit (14)"
        elif spelled in seen:
            reason = f"snapshot \"{spelled}\" is already named at line {seen[spelled].line}; each name appears once in a module (14)"
        else:
            seen[spelled] = tok
            continue
        dc.rec("E-TST-003", reason, "LANG-14-07", tok, {"name": spelled if spelled is not None else tok.text, "reason": reason})
