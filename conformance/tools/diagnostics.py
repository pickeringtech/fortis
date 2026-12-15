"""Diagnostic records (Delivery Programme 7.1, 7.3, 7.4; PROG-DIA-01/07/08).

A record is a dict with the common fields and a `fields` object carrying its class's mandatory
fields; the text rendering is derived from the record and carries nothing the record does not.
`validate` reads reference/schemas/diagnostic.schema.json, the same contract embedded by Rust.
The small schema evaluator uses no third-party dependencies.
"""
from __future__ import annotations

import json
import os
import sys
import re
from pathlib import Path
from typing import Dict, List, Optional

# One published contract, shared with fortis-diag's embedded schema (X-810).
SCHEMA = json.loads((Path(__file__).resolve().parents[2] / 'reference/schemas/diagnostic.schema.json').read_text(encoding='utf-8'))
CLASSES: List[dict] = [dict(name=name, **metadata, fields=next(
    branch['then']['properties']['fields']['required'] for branch in SCHEMA['allOf']
    if branch.get('if', {}).get('properties', {}).get('class', {}).get('const') == name
    and 'properties' in branch.get('then', {})))
    for name, metadata in SCHEMA['x-fortis-classes'].items()]
COMMON = SCHEMA['required']
SEVERITIES = set(SCHEMA['properties']['severity']['enum'])
STATUSES = set(SCHEMA['properties']['status']['enum'])


def class_of(code: str) -> Optional[dict]:
    if not isinstance(code, str):
        return None
    exact = [c for c in CLASSES if code in c["prefixes"]]
    if exact:
        return exact[0]
    for c in CLASSES:
        if any(code.startswith(p + "-") for p in c["prefixes"] if p.count("-") == 1):
            return c
    return None


# A list literal's call names the standard `List` under an alias no source can write (parser.py STANDARD_ALIAS, X-1379).
# A record never shows it: the call reads `List.of(…)`, and a span of the alias alone reads `List` (fortis-diag alike).
STANDARD_ALIAS = "$prelude"


def unaliased(value):
    """`value` (a message, or a field's value at any depth) without the standard alias; the very object when it has none."""
    if isinstance(value, str):
        if STANDARD_ALIAS not in value:
            return value
        if value == STANDARD_ALIAS:
            return "List"
        return value.replace(STANDARD_ALIAS + " . ", "").replace(STANDARD_ALIAS + ".", "")
    if isinstance(value, list):
        again = [unaliased(v) for v in value]
        return value if all(a is b for a, b in zip(again, value)) else again
    if isinstance(value, dict):
        again = {k: unaliased(v) for k, v in value.items()}
        return value if all(again[k] is v for k, v in value.items()) else again
    return value


def make(code: str, message: str, rule: str, file: str, line: int, column: int, fields: Dict, *,
         severity: str = "error", status: str = "violated", correction: Optional[dict] = None) -> dict:
    cls = class_of(code)
    message, fields = unaliased(message), unaliased(fields)
    if isinstance(file, str):
        file = file.replace(os.sep, "/")    # a record's file is a portable path, `/` on every host (D-2200)
    rec = {"class": cls["name"] if cls else None, "code": code, "message": message, "rule": rule,
           "file": file, "line": line, "column": column, "severity": severity, "status": status, "fields": fields}
    if correction is not None:
        rec["correction"] = correction
    return rec


def _is_type(value, kind) -> bool:
    """JSON Schema's types, without coercion: a Boolean is no integer or number, and a number is an int or a float."""
    if kind == 'null':
        return value is None
    if kind == 'number':
        return type(value) in (int, float)
    return type(value) is {'object': dict, 'array': list, 'string': str, 'integer': int, 'boolean': bool}[kind]


def _closest(branches, path):
    """The errors of the branch that failed least, preferring one whose type the value has: a value of the right
    type that breaks a branch says more than the `null` branch beside it."""
    typed = [b for b in branches if not (len(b) == 1 and b[0].startswith(f'{path}: expected '))]
    return min(typed or branches, key=len)


def schema_errors(value, schema, path='$', root=None):
    """The JSON Schema vocabulary used by the published record contracts, without coercion. `$ref` names a member of
    the root's `$defs` (`#/$defs/NAME`); `type` may list several types; `oneOf` needs exactly one branch to hold and
    `anyOf` at least one (reference/schemas/telemetry.schema.json uses them; X-1412)."""
    root = schema if root is None else root
    if '$ref' in schema:
        ref = schema['$ref']
        if not ref.startswith('#/$defs/'):
            return [f'{path}: unsupported reference {ref}']
        return schema_errors(value, root['$defs'][ref[len('#/$defs/'):]], path, root)
    errors = []
    kind = schema.get('type')
    if isinstance(kind, list):
        if not any(_is_type(value, k) for k in kind):
            return [f'{path}: expected {" or ".join(kind)}']
    elif kind and not _is_type(value, kind):
        return [f'{path}: expected {kind}']
    if 'const' in schema and value != schema['const']:
        errors.append(f'{path}: wrong constant')
    if 'enum' in schema and value not in schema['enum']:
        errors.append(f'{path}: value outside enum')
    if type(value) is int and value < schema.get('minimum', value):
        errors.append(f'{path}: below minimum')
    if isinstance(value, str) and 'pattern' in schema and re.fullmatch(schema['pattern'], value) is None:
        errors.append(f'{path}: pattern mismatch')
    if isinstance(value, dict):
        errors.extend(f'{path}: missing {key}' for key in schema.get('required', []) if key not in value)
        for key, child in schema.get('properties', {}).items():
            if key in value:
                errors.extend(schema_errors(value[key], child, path + '.' + key, root))
    if isinstance(value, list):
        if len(value) < schema.get('minItems', 0):
            errors.append(f'{path}: too few items')
        if 'items' in schema:
            for i, item in enumerate(value):
                errors.extend(schema_errors(item, schema['items'], f'{path}[{i}]', root))
    for child in schema.get('allOf', []):
        errors.extend(schema_errors(value, child, path, root))
    if 'oneOf' in schema:
        branches = [schema_errors(value, child, path, root) for child in schema['oneOf']]
        held = sum(1 for b in branches if not b)
        if held == 0:
            errors.extend(_closest(branches, path))
        elif held > 1:
            errors.append(f'{path}: more than one of oneOf holds')
    if 'anyOf' in schema:
        branches = [schema_errors(value, child, path, root) for child in schema['anyOf']]
        if all(branches):
            errors.extend(_closest(branches, path))
    if 'if' in schema and not schema_errors(value, schema['if'], path, root):
        errors.extend(schema_errors(value, schema.get('then', {}), path, root))
    if 'not' in schema and not schema_errors(value, schema['not'], path, root):
        errors.append(f'{path}: forbidden field combination')
    return errors


def validate(rec: dict) -> List[str]:
    if isinstance(rec, dict) and rec.get("kind") == "coverage":
        return validate_coverage(rec)
    if isinstance(rec, dict) and rec.get("kind") in ("guarantee", "diff-summary"):
        return validate_review(rec)
    """Reject malformed input against the published schema and its code/class identity table."""
    errors = schema_errors(rec, SCHEMA)
    if isinstance(rec, dict):
        cls = class_of(rec.get('code'))
        if cls is None or rec.get('class') != cls['name']:
            errors.append('code does not belong to the written class')
    return errors


def render_text(rec: dict) -> str:
    head = f"{rec['file']}:{rec['line']}:{rec['column']}: {rec['severity']} {rec['code']} [{rec['rule']}] ({rec['class']}, {rec['status']}): {rec['message']}"
    lines = [head]
    # field values and replacements as JSON, so the text carries each value exactly (the production renderer,
    # fortis_diag::Record::render_text, writes the same text; PROG-DIA-05)
    for k, v in rec["fields"].items():
        lines.append(f"    {k}: {json.dumps(v, ensure_ascii=False)}")
    if rec.get("correction"):
        lines.append(f"    correction: {rec['correction'].get('kind', '')}".rstrip())
        for e in rec["correction"]["edits"]:
            lines.append(f"      {e['file']}:{e['line']}:{e['column']}-{e['end_line']}:{e['end_column']} -> {json.dumps(e['replacement'], ensure_ascii=False)}")
    return "\n".join(lines)


# `--format json` writes a record compactly: no space after `,` and `:`, the same JSON value (the owner's decision of
# 27 November 2026); fortis_diag::Json::write_compact writes the same bytes
SEPARATORS = (",", ":")


def record_json(value, ascii: bool = False) -> str:
    """A record's JSON line as `--format json` writes it, on every command of both toolchains: keys sorted, compact.
    `ascii` escapes every other character as `\\uXXXX`, as a runtime record's line is written (X-1295)."""
    return json.dumps(value, sort_keys=True, ensure_ascii=ascii, separators=SEPARATORS)


def to_json_line(rec: dict) -> str:
    return record_json(rec)


def _applicable(value, rule: dict, out: list) -> list:
    """The rule nodes of `rule` that apply to `value`: the rule itself, its `allOf` members, and the `then` of each
    `if` that `value` meets, at every depth of that nesting."""
    out.append(rule)
    for child in rule.get("allOf", []):
        _applicable(value, child, out)
    if "if" in rule and "then" in rule and not schema_errors(value, rule["if"]):
        _applicable(value, rule["then"], out)
    return out


def _same(a, b) -> bool:
    """JSON equality: `false` is not `0`, and `[]` is not `""`."""
    return json.dumps(a, sort_keys=True) == json.dumps(b, sort_keys=True)


def _defaults(value, rules: list, short: bool):
    """`value` under `rules` with each field at the `default` its rules publish left out (`short`), or with each field
    they give a default that `value` lacks put back (not `short`), at every depth; fortis_diag::schema's `defaults`."""
    if not isinstance(value, dict):
        return value
    nodes = []
    for rule in rules:
        _applicable(value, rule, nodes)
    out = {}
    for key, v in value.items():
        subs = [n["properties"][key] for n in nodes if key in n.get("properties", {})]
        if short and any("default" in s and _same(s["default"], v) for s in subs):
            continue
        out[key] = _defaults(v, subs, short)
    if not short:
        for n in nodes:
            for key, child in n.get("properties", {}).items():
                if "default" in child and key not in out:
                    out[key] = json.loads(json.dumps(child["default"]))
    return out


def short(rec: dict) -> dict:
    """A diagnostic record in its short form (`check --format json --short`): each field at the default that
    reference/schemas/diagnostic.schema.json publishes for it is left out. A record of another kind is unchanged."""
    if not isinstance(rec, dict) or "kind" in rec:
        return rec
    return _defaults(rec, [SCHEMA], True)


def filled(rec: dict) -> dict:
    """A short diagnostic record made whole again: each field the schema gives a default that the record lacks is put
    back, so `filled(short(r)) == r` for every record."""
    if not isinstance(rec, dict) or "kind" in rec:
        return rec
    return _defaults(rec, [SCHEMA], False)


def to_short_line(rec: dict) -> str:
    """A record's line as `--format json --short` writes it: compact, its fields at their defaults left out."""
    return record_json(short(rec))


def emit(records: List[dict], stream=None, fmt: Optional[str] = None) -> None:
    """Text on a terminal, JSON lines on a pipe, `fmt` overrides (Programme 7.4)."""
    stream = stream or sys.stdout
    if fmt is None:
        fmt = "text" if stream.isatty() else "json"
    for r in records:
        stream.write((render_text(r) if fmt == "text" else to_json_line(r)) + "\n")


def validate_coverage(rec):
    from pathlib import Path
    schema = json.loads((Path(__file__).resolve().parents[2] / 'reference/schemas/coverage.schema.json').read_text(encoding='utf-8'))
    errors = schema_errors(rec, schema)
    for key in ('lines', 'branches', 'failures'):
        c = rec.get(key)
        if type(c) is dict and type(c.get('hit')) is int and type(c.get('total')) is int and c['hit'] > c['total']:
            errors.append(f'{key}: hits exceed total')
    return errors


REVIEW_SCHEMA = json.loads((Path(__file__).resolve().parents[2] / 'reference/schemas/review.schema.json').read_text(encoding='utf-8'))


def validate_review(rec) -> List[str]:
    """A record of the guarantee diff (`guarantee` or `diff-summary`; v0.9 R3, PROG-PRD-03) against
    reference/schemas/review.schema.json, the contract fortis-diag's `validate_review` embeds too."""
    return schema_errors(rec, REVIEW_SCHEMA)
