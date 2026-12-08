"""Regenerate the HTML5 character-reference table used by the Rust HTML verifier.

The source is Python's standard-library html.entities.html5 mapping (WHATWG HTML
named character references, including the legacy semicolon-less spellings).
The reference verifier uses html.unescape from that same standard library.
Run with --write after deliberately updating the source; otherwise check it.
"""
from pathlib import Path
import html.entities
import json
import sys


def generated():
    return json.dumps(html.entities.html5, ensure_ascii=False, indent=2, sort_keys=True) + '\n'


def main():
    path = Path(__file__).resolve().parents[2] / 'reference/html/entities.json'
    expected = generated()
    if '--write' in sys.argv:
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(expected, encoding='utf-8', newline='')
        return 0
    if path.read_text(encoding='utf-8') != expected:
        print('HTML character references are stale; run python3 -I conformance/tools/html_entities.py --write')
        return 1
    return 0


if __name__ == '__main__':
    import os
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    raise SystemExit(main())
