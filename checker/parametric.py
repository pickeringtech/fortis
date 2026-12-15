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

MODULES = ('prelude', 'text', 'collections', 'numeric', 'time', 'money', 'host', 'config', 'security', 'regex')
PATH = ROOT / 'reference/library/parametric-effects.json'


def cancellation_type(t):
    from checker.types import Named, TypeParam, OptionalT, TupleT, RecordT
    if isinstance(t, TypeParam): return ["parameter", t.name]
    if isinstance(t, Named): return ["named", t.name, [cancellation_type(a) for a in t.args], t.package]
    if isinstance(t, OptionalT): return ["optional", cancellation_type(t.inner)]
    if isinstance(t, TupleT): return ["tuple", [cancellation_type(a) for a in t.items]]
    if isinstance(t, RecordT): return ["record", [[n, cancellation_type(a)] for n, a in t.fields]]
    raise ValueError(f"unsupported cancellation obligation: {t}")


def derive():
    library = names.Library(parser.load_grammar(str(ROOT / 'reference/grammar/fortis.ebnf')))
    sources, operations, cancellation = {}, [], []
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
            if summary.cancels or summary.cancel_params or summary.cancel_guards:
                guards = [[cancellation_type(t), d, sorted(p)] for t, d, p in summary.cancel_guards]
                cancellation.append([f'fortis.{short}', owner, name, summary.cancels, sorted(summary.cancel_params), sorted(guards, key=repr)])
            for (parameter, operation), claims in sorted(summary.terms.items()):
                operations.append([f'fortis.{short}', owner, name, parameter, operation, dict(sorted(claims.items()))])
    return {'schema': 'fortis.parametric-effects/v1', 'sources': sources, 'operations': operations, 'cancellation': cancellation}


def main():
    write = '--write' in sys.argv
    for _ in range(64):
        before = json.loads(PATH.read_text(encoding='utf-8'))
        after = derive()
        if before == after:
            print(f'parametric effects: {len(after["operations"])} terms, source hashes current')
            return 0
        if not write:
            print('stale parametric effects: run python3 -I checker/parametric.py --write')
            return 1
        PATH.write_text(json.dumps(after, indent=2) + '\n', encoding='utf-8', newline='')
        effects.parametric_document.cache_clear()
        effects.parametric_modules.cache_clear()
        effects.parametric_data.cache_clear()
        effects.cancellation_data.cache_clear()
    raise RuntimeError('library parametric effects did not converge')


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
