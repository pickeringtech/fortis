"""A package whose project.yaml does not load is refused with one record, written where the command writes its records
(docs/agent/records.md): `check`, `test` and `build` on standard output, with their other records (D-1878), and the
program commands `run` and `run --vm` on standard error, so that standard output stays the program's (D-906, D-2311).
Each command of both toolchains, the same record, exit status 1."""
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

from support import ROOT
import hostcmd

FORTIS = [sys.executable, "-I", str(ROOT / "bin" / "fortis")]
FORTISC = Path(hostcmd.executable(ROOT / "compiler" / "target" / "release" / "fortisc"))
MAIN = 'import fortis.host { Console }\n\nfunc main(console: Console) {\n  console.print("hi")\n}\n'


class ManifestStreams(unittest.TestCase):
    def setUp(self):
        self.top = Path(tempfile.mkdtemp(prefix="fortis-manifest-streams-"))
        self.addCleanup(shutil.rmtree, self.top, True)
        package = self.top / "broken"
        (package / "src").mkdir(parents=True)
        (package / "project.yaml").write_text("name: broken\nversion: 1.0.0\nentry: main\nunknown: 1\n", encoding="utf-8", newline="")
        (package / "src" / "main.ft").write_text(MAIN, encoding="utf-8", newline="")

    def where(self, command):
        """(the stream that holds the record, the record) of `command` run in the package's parent folder."""
        r = subprocess.run([str(c) for c in command], cwd=self.top, capture_output=True, encoding="utf-8", timeout=600)
        self.assertEqual(r.returncode, 1, r.stdout + r.stderr)
        found = [(stream, json.loads(line)) for stream, text in (("stdout", r.stdout), ("stderr", r.stderr)) for line in text.splitlines() if line.startswith("{")]
        self.assertEqual(len(found), 1, found)
        stream, record = found[0]
        self.assertEqual((record["code"], record["file"].rsplit("/", 1)[-1]), ("E-NAM-001", "project.yaml"))
        return stream, record

    def test_each_command_writes_the_refusal_where_it_writes_records(self):
        commands = [(["check"], "stdout"), (["test"], "stdout"), (["run"], "stderr")]
        records = []
        for args, stream in commands:
            with self.subTest("fortis", command=args):
                got, record = self.where([*FORTIS, *args, "--format", "json", "broken"])
                self.assertEqual(got, stream)
                records.append(record)
        if FORTISC.is_file():
            for command, stream in (([*FORTIS, "run", "--vm"], "stderr"), ([*FORTIS, "build"], "stdout"), ([FORTISC, "check"], "stdout"),
                                    ([FORTISC, "build"], "stdout"), ([FORTISC, "test"], "stdout")):
                with self.subTest(command=[Path(str(c)).name for c in command]):
                    got, record = self.where([*command, "--format", "json", "broken"])
                    self.assertEqual(got, stream)
                    records.append(record)
        self.assertEqual([r["message"] for r in records], [records[0]["message"]] * len(records))


if __name__ == "__main__":
    unittest.main()
