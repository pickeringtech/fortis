"""An `error` declaration's `code` (LR 10.3; X-1364; D-2360, D-2361): the record and the suggested code of a declaration
without one, two errors of a package with the same code, and an empty code. Each row of
tests/cases/names/error_codes.json is written as files and checked as `fortis check` checks them, its records compared in
order, and every correction made: the files must then read as `fixed` says (shared with fortisc's tests/error_codes.rs)."""
import contextlib
import io
import json
import os
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
import tempfile
import unittest

from support import ROOT, table_tests
from diagnostics_check import apply_edits

_loader = SourceFileLoader("fortis_error_codes_cli", str(ROOT / "bin" / "fortis"))
CLI = module_from_spec(spec_from_loader(_loader.name, _loader))
_loader.exec_module(CLI)


def checked(folder, target):
    """The records `fortis check TARGET` prints, with the files named from `folder`, and its exit status."""
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        status = CLI.main(["check", "--format", "json", str(Path(folder) / target)])
    # a file of this checkout is named from its root, and the gate's temporary folder is below it
    text = out.getvalue()
    real = os.path.realpath(folder)
    for base in (str(folder), real, os.path.relpath(real, os.path.realpath(ROOT))):
        text = text.replace(json.dumps(base.replace(os.sep, "/") + "/")[1:-1], "")
    return [json.loads(line) for line in text.splitlines() if line.startswith("{")], status


def check(test, data, expect):
    with tempfile.TemporaryDirectory() as folder:
        for name, text in data["files"].items():
            path = Path(folder) / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="utf-8", newline="")
        records, status = checked(folder, data["check"])
    test.assertEqual([[r["code"], r["severity"], f"{r['file']}:{r['line']}:{r['column']}", r["message"]] for r in records], expect["records"])
    test.assertEqual(status, int(any(r["severity"] == "error" for r in records)))
    edits = {}
    for e in (e for r in records for e in (r.get("correction") or {}).get("edits", [])):
        edits.setdefault(e["file"], []).append(e)
    test.assertEqual({f: apply_edits(data["files"][f], es) for f, es in edits.items()}, expect["fixed"])


class ErrorCodes(unittest.TestCase):
    pass


table_tests(ErrorCodes, "names/error_codes.json", check)
