"""Generated optional representation facts for the core library (X-800).

These are the same facts the runtime collector computes, with source positions instead
of process-local node identities. A source or collector change makes the cache unusable;
the interpreter then collects facts lazily. Regenerate with --write and verify with --check.
"""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parent.parent
CACHE = ROOT / 'reference/library/optional-actions.json'


def fingerprint():
    """Include every input to collection, excluding the generated output itself."""
    paths = set((ROOT / 'checker').glob('*.py'))
    paths.update((ROOT / 'library/fortis').glob('*.ft'))
    paths.update(p for p in (ROOT / 'reference/library').rglob('*')
                 if p.is_file() and p != CACHE)
    paths.update(ROOT / p for p in (
        'interpreter/type_facts.py', 'interpreter/library_facts.py',
        'conformance/tools/tree.py', 'conformance/tools/names.py',
        'conformance/tools/lexer.py', 'conformance/tools/parser.py',
        'conformance/generated/fortis_parser.py',
        'reference/grammar/fortis.ebnf'))
    digest = hashlib.sha256()
    # each file by its names below the root, compared name by name as a POSIX path sorts, and hashed with `/`: the
    # committed fingerprint is the same on every host (a Windows path sorts case-blind, with `\`; D-2200)
    for path in sorted(paths, key=lambda p: p.relative_to(ROOT).parts):
        digest.update(path.relative_to(ROOT).as_posix().encode() + b'\0')
        digest.update(path.read_bytes())
    return digest.hexdigest()


def read_cache(path=CACHE):
    try:
        data = json.loads(Path(path).read_text(encoding='utf-8'))
    except (FileNotFoundError, ValueError):
        return None
    if data.get('schema') != 1 or data.get('fingerprint') != fingerprint():
        return None
    return {module: {tuple(row[:-1]): row[-1] for row in rows}
            for module, rows in data['modules'].items()}


def generate():
    sys.path.insert(0, str(ROOT))
    sys.path.insert(0, str(ROOT / 'conformance/tools'))
    import names
    from interpreter.eval import library
    from interpreter.type_facts import optional_actions
    entries = library()
    context = entries['prelude']['facts_context']
    declarations = names.Library(context['rec'])
    modules = {}
    for module, entry in entries.items():
        actions = optional_actions(entry['tree'], declarations, entry['file'], entry['module'])
        modules[module] = [list(key[1:]) + [count] for key, count in sorted(actions.items())]
    return {'schema': 1, 'fingerprint': fingerprint(), 'modules': modules}


def main(argv):
    if argv not in (['--write'], ['--check']):
        print('usage: python3 -I interpreter/library_facts.py --write|--check', file=sys.stderr)
        return 2
    data = generate()
    if argv == ['--write']:
        CACHE.write_text(json.dumps(data, indent=1) + '\n', encoding='utf-8', newline='')
        print(f'wrote {CACHE.relative_to(ROOT)}')
        return 0
    actual = json.loads(CACHE.read_text(encoding='utf-8')) if CACHE.exists() else None
    if data != actual:
        print('library optional facts differ; regenerate with --write', file=sys.stderr)
        return 1
    print('library optional facts agree with the collector')
    return 0


if __name__ == '__main__':
    import os
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'conformance', 'tools'))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
