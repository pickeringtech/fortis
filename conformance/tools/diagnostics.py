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


def make(code: str, message: str, rule: str, file: str, line: int, column: int, fields: Dict, *,
         severity: str = "error", status: str = "violated", correction: Optional[dict] = None) -> dict:
    cls = class_of(code)
    if isinstance(file, str):
        file = file.replace(os.sep, "/")    # a record's file is a portable path, `/` on every host (D-2200)
    rec = {"class": cls["name"] if cls else None, "code": code, "message": message, "rule": rule,
           "file": file, "line": line, "column": column, "severity": severity, "status": status, "fields": fields}
    if correction is not None:
        rec["correction"] = correction
    return rec


def schema_errors(value, schema, path='$'):
    """The JSON Schema vocabulary used by the published record contract, without coercion."""
    errors = []
    kind = schema.get('type')
    types = {'object': dict, 'array': list, 'string': str, 'integer': int, 'boolean': bool}
    if kind and type(value) is not types[kind]:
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
                errors.extend(schema_errors(value[key], child, path + '.' + key))
    if isinstance(value, list):
        if len(value) < schema.get('minItems', 0):
            errors.append(f'{path}: too few items')
        if 'items' in schema:
            for i, item in enumerate(value):
                errors.extend(schema_errors(item, schema['items'], f'{path}[{i}]'))
    for child in schema.get('allOf', []):
        errors.extend(schema_errors(value, child, path))
    if 'if' in schema and not schema_errors(value, schema['if'], path):
        errors.extend(schema_errors(value, schema.get('then', {}), path))
    if 'not' in schema and not schema_errors(value, schema['not'], path):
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


def to_json_line(rec: dict) -> str:
    return json.dumps(rec, sort_keys=True, ensure_ascii=False)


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
