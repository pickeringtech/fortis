#!/usr/bin/env python3
"""The SQLite oracle for the sqlite binding (LR 16.3; X-993, X-1406).

For every accepted case of tests/cases/data/blocks.json, this runs the statement the binding gives through Python's
sqlite3, against the STRICT tables the models' own `createTable` statements make: first on empty tables, then on
tables filled with each column's extremes, NULLs and awkward text, with hole values drawn from each hole type's
range. Every value that comes back must have the type and nullability the binding inferred for its column: an
integer within its refinement or newtype, a variant of its enum, a real for Float, 0 or 1 for Bool, text within its
scalar count, and NULL only where the column may be NULL. Labels must be the ones the row check matched. Writes run
in a transaction that is rolled back. Local, seconds, no Docker.

Two outcomes are documented rather than checked (design-blocks B.7, decision 18): SQLite turns an overflowing
`+ - *` into a REAL, which a STRICT INTEGER column refuses, and an overflowing SUM fails. They are counted.

Usage: python3 -I conformance/tools/sql_oracle.py [--json REPORT] [--seed N]
"""
from __future__ import annotations

import argparse
import json
import os
import random
import sqlite3
import sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', '..'))
sys.path.insert(0, ROOT)
sys.path.insert(0, os.path.join(ROOT, 'conformance', 'tools'))

from checker import models, sql_binding as sb  # noqa: E402
from checker.model_sources import package_context  # noqa: E402

DOCUMENTED = ('cannot store REAL value in INTEGER column', 'integer overflow')
TEXTS = ['', 'a', "it's", '😀 snowman ☃', 'Tea', 'Coffee', 'Cocoa', '%_\\', ' trailing ', 'x' * 254]


def ddl(schema_source):
    defs, _, _ = package_context(schema_source, os.path.join(ROOT, 'build', 'sql_oracle_schema.ft'))
    found, problems = models.analyse(schema_source, defs)
    if problems:
        raise SystemExit('sql_oracle: the schema source has model problems: ' + json.dumps(problems))
    return [models.statements(m)['createTable'] for m in found]


def values_of(t: sb.SqlType, nullable: bool, rng: random.Random, count: int):
    """Values of a type at its edges and a few within: what a column may hold, or a hole may bind."""
    out = []
    if t.kind == 'enum':
        out = list(t.variants)
    elif t.base == 'Bool':
        out = [0, 1]
    elif t.base == 'Float':
        out = [0.0, -1.5, 1.5, 1e308, -1e308, 2.5e-308, 3.0]
    elif t.base == 'Int':
        lo, hi = t.bounds()
        lo = -(1 << 63) if lo is None else max(lo, -(1 << 63))
        hi = (1 << 63) - 1 if hi is None else min(hi, (1 << 63) - 1)
        out = sorted({lo, hi, min(max(0, lo), hi), min(max(1, lo), hi), min(lo + 1, hi), max(hi - 1, lo)})
        out += [rng.randint(lo, hi) for _ in range(2)]
    elif t.base == 'String':
        lo, hi = t.bounds()
        out = [s for s in TEXTS if (lo is None or len(s) >= lo) and (hi is None or len(s) <= hi)]
        if not out:
            out = ['y' * (lo or 1)]
    if nullable:
        out.append(None)
    rng.shuffle(out)
    return (out * (count // max(1, len(out)) + 1))[:max(count, len(out))]


def table_rows(table: sb.Table, rng: random.Random, count: int):
    columns = [c for c in table.columns if not c.generated]
    pools = {c.name: values_of(c.type, c.nullable, rng, count) for c in columns}
    rows = []
    for i in range(count):
        row = {c.storage: pools[c.name][i % len(pools[c.name])] for c in columns}
        rows.append(row)
    return rows


def fill(conn, tables, rng, count):
    for table in tables:
        for row in table_rows(table, rng, count):
            names = list(row)
            try:
                conn.execute('INSERT INTO "' + table.name + '" (' + ', '.join('"' + n + '"' for n in names) + ') VALUES (' + ', '.join('?' for _ in names) + ')',
                             [row[n] for n in names])
            except sqlite3.IntegrityError:
                pass                       # a repeated key; the table keeps the first


def check_value(label, t: sb.SqlType, nullable: bool, value):
    """The problem with one returned value, or None."""
    if value is None:
        return None if nullable else 'NULL in a column inferred not to be NULL'
    if t.kind == 'enum':
        return None if value in t.variants else 'not a variant of ' + t.ident + ': ' + repr(value)
    if t.base == 'Bool':
        return None if type(value) is int and value in (0, 1) else 'not a Bool: ' + repr(value)
    if t.base == 'Float':
        # the runtime reads an INTEGER cell as a Float too (a CASE or COALESCE may mix them)
        return None if type(value) in (float, int) else 'not a number: ' + repr(value)
    if t.base == 'Int':
        if type(value) is not int:
            return 'not an INTEGER: ' + repr(value)
        lo, hi = t.bounds()
        if (lo is not None and value < lo) or (hi is not None and value > hi):
            return 'outside ' + t.show() + ': ' + repr(value)
        return None
    if t.base == 'String':
        if type(value) is not str:
            return 'not TEXT: ' + repr(value)
        lo, hi = t.bounds()
        n = len(value)
        if (lo is not None and n < lo) or (hi is not None and n > hi):
            return 'outside ' + t.show() + ': ' + repr(value)
        return None
    return 'an unexpected type ' + t.show()


def run_case(row, schemas, creates, seed):
    data = row['input']
    if data.get('dialect', 'sqlite') != 'sqlite' or 'statement' not in row['expect']:
        return None
    schema = schemas[data['schema']]
    elab = sb.from_case(data, schemas)
    if elab.raw:
        return None
    named = schema.get('types', {})
    tables = [sb.table_from_json(t, named) for t in schema['tables']]
    holes = [sb.parse_type(h, named) for h in data.get('holes', [])]
    rng = random.Random(f'{seed}:{row["name"]}')
    result = {'name': row['name'], 'runs': 0, 'rows': 0, 'documented': 0, 'problems': []}
    for fill_count in (0, 12):
        conn = sqlite3.connect(':memory:')
        try:
            for create in creates:
                conn.execute(create)
            fill(conn, tables, rng, fill_count)
            conn.commit()
            pools = [values_of(t, optional, rng, 6) for t, optional in holes]
            for attempt in range(6 if holes else 1):
                params = [pool[(attempt + k) % len(pool)] for k, pool in enumerate(pools)]
                conn.execute('SAVEPOINT oracle')
                try:
                    cursor = conn.execute(elab.statement, params)
                    returned = cursor.fetchall()
                    labels = [d[0] for d in cursor.description] if cursor.description else []
                except sqlite3.IntegrityError as e:
                    if 'UNIQUE' in str(e) or 'PRIMARY KEY' in str(e) or any(d in str(e) for d in DOCUMENTED):
                        result['documented'] += 1
                        continue
                    result['problems'].append({'params': repr(params), 'error': str(e)})
                    continue
                except sqlite3.Error as e:
                    if any(d in str(e) for d in DOCUMENTED):
                        result['documented'] += 1
                        continue
                    result['problems'].append({'params': repr(params), 'error': str(e)})
                    continue
                finally:
                    conn.execute('ROLLBACK TO oracle')
                    conn.execute('RELEASE oracle')
                result['runs'] += 1
                if elab.kind in ('query', 'returning'):
                    wanted = [label for label, _, _ in elab.types]
                    if not elab.scalar and [l.lower() for l in labels] != [w.lower() for w in wanted]:
                        result['problems'].append({'labels': labels, 'expected': wanted})
                    for values in returned:
                        result['rows'] += 1
                        for (label, t, nullable), value in zip(elab.types, values):
                            if t.base == 'Int' and type(value) is float and abs(value) >= 2.0 ** 63:
                                result['documented'] += 1      # `+ - *` overflowed into a REAL (B.7, decision 18)
                                continue
                            problem = check_value(label, t, nullable, value)
                            if problem:
                                result['problems'].append({'params': repr(params), 'column': label, 'problem': problem})
                elif returned:
                    result['problems'].append({'problem': 'a change returned rows'})
        finally:
            conn.close()
    return result


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    ap.add_argument('--json', help='write a report here')
    ap.add_argument('--seed', default='0')
    args = ap.parse_args(argv)
    cases_dir = os.path.join(ROOT, 'tests', 'cases', 'data')
    with open(os.path.join(cases_dir, 'block_schemas.json'), encoding='utf-8') as f:
        schema_rows = json.load(f)
    schemas = {r['name']: r['expect'] for r in schema_rows}
    creates = {r['name']: ddl(r['input']['source']) for r in schema_rows}
    with open(os.path.join(cases_dir, 'blocks.json'), encoding='utf-8') as f:
        rows = json.load(f)
    results = [r for r in (run_case(row, schemas, creates[row['input']['schema']], args.seed) for row in rows) if r is not None]
    failed = [r for r in results if r['problems']]
    report = {'sqlite': sqlite3.sqlite_version, 'cases': len(results), 'runs': sum(r['runs'] for r in results),
              'rows': sum(r['rows'] for r in results), 'documented': sum(r['documented'] for r in results),
              'failed': [{'name': r['name'], 'problems': r['problems'][:5]} for r in failed]}
    if args.json:
        with open(args.json, 'w', encoding='utf-8', newline='') as f:
            f.write(json.dumps(report, indent=1, ensure_ascii=False) + '\n')
    for r in failed:
        print('FAIL ' + r['name'] + ': ' + json.dumps(r['problems'][:3], ensure_ascii=False))
    print(f"sql_oracle: {report['cases']} accepted cases, {report['runs']} runs, {report['rows']} rows checked, "
          f"{report['documented']} documented outcomes (overflow, a repeated key), {len(failed)} failed (SQLite {report['sqlite']})")
    return 1 if failed else 0


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
