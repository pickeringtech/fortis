"""Derive the shared parametric effect table from Fortis library bodies (X-757).

Run `python3 -I checker/parametric.py --write` after changing those bodies. Without
--write, check that the published terms still equal the analysis. The table adds
dependent obligations to the public signatures; concrete effects still use their
written guarantees and audited intrinsic metadata.
"""
import hashlib
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT), str(ROOT / 'conformance/tools')]

import names
import parser
from checker import check, effects

MODULES = ('prelude', 'text', 'collections', 'numeric', 'time', 'money', 'host')
PATH = ROOT / 'reference/library/parametric-effects.json'


def derive():
    library = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
    sources, operations = {}, []
    for short in MODULES:
        path = f'library/fortis/{short}.ft'
        source = (ROOT / path).read_bytes()
        sources[path] = hashlib.sha256(source).hexdigest()
        records = check.check_source(library, source.decode(), path, module=f'fortis.{short}', package='fortis')
        if records:
            raise ValueError(f'{path}: {records}')
        for label, summary in sorted(check.LAST_TYPER.summaries.items()):
            if ' ' not in label:
                continue
            kind, name = label.split(' ', 1)
            if kind not in ('method', 'function'):
                continue
            owner, name = name.split('.', 1) if kind == 'method' else (None, name)
            for (parameter, operation), claims in sorted(summary.terms.items()):
                operations.append([f'fortis.{short}', owner, name, parameter, operation, dict(sorted(claims.items()))])
    return {'schema': 'fortis.parametric-effects/v1', 'sources': sources, 'operations': operations}


def main():
    write = '--write' in sys.argv
    for _ in range(64):
        before = json.loads(PATH.read_text())
        after = derive()
        if before == after:
            print(f'parametric effects: {len(after["operations"])} terms, source hashes current')
            return 0
        if not write:
            print('stale parametric effects: run python3 -I checker/parametric.py --write')
            return 1
        PATH.write_text(json.dumps(after, indent=2) + '\n')
        effects.parametric_document.cache_clear()
        effects.parametric_modules.cache_clear()
        effects.parametric_data.cache_clear()
    raise RuntimeError('library parametric effects did not converge')


if __name__ == '__main__':
    sys.exit(main())
