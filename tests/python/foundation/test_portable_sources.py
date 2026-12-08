"""What production code reads from POSIX-only paths, and what a host without them is told (D-1771, X-1230)."""
import os
from pathlib import Path
import re
import unittest

from support import ROOT  # first: it puts the gate's tools on the path
import vm_probe

# Every quoted /dev/urandom, /dev/random or /proc path in production source under compiler/ and interpreter/ (test
# files and directories, vendored crates and build output aside), and what happens on a host that lacks it. A new
# read is added here with its treatment, or given a portable source, as telemetry's incarnation was (D-1771).
POSIX_READS = {
    ("compiler/crates/fortis-runtime/src/test_capabilities.rs", "/proc/self/fd/{}"):
        "the Linux `nofollow` module only; Windows walks by name (D-1783), macOS has its own",
    ("compiler/crates/fortis-vm/src/session.rs", "/proc/self/status"):
        "resident set: without the file the record says `rss_available: false` (X-1241)",
    ("compiler/query-db/src/package.rs", "/proc/self/status"):
        "resident set: `rss_available: false` without it; the querydb step runs on Linux only (X-1241)",
    ("compiler/crates/fortisc/src/main.rs", "/proc/self/task"):
        "`fortisc vm --probe`'s sample, read on Linux only; elsewhere the line says `unavailable` (X-1230)",
    ("compiler/crates/fortis-mir/src/cache.rs", "/proc/self/exe"):
        "the running toolchain's build ID, the core library IR cache's key, read on Linux only; elsewhere (or without "
        "the file) the cache keeps nothing and the IR is built as before (D-2240)",
    ("compiler/crates/fortis-testkit/src/process.rs", "/proc"):
        "`wait_working`, for the Rust tests: whether a child still works; without it the wall limit alone bounds one (D-2277)",
    ("compiler/crates/fortis-testkit/src/process.rs", "/proc/self/stat"):
        "its own test, which judges the idle limit only where the file exists (D-2277)",
    ("interpreter/intrinsics.py", "/proc/self/fd"):
        "`Tls.load` names its checked descriptors there on POSIX; Windows reads copies (D-1783)",
}
LITERAL = re.compile(r"""["'](/dev/u?random\b[^"']*|/proc(?:/[^"']*)?)["']""")
LEFT_OUT = {"target", "vendor", "tests", "__pycache__"}


def production_sources():
    for top in ("compiler", "interpreter"):
        for directory, children, names in os.walk(ROOT / top):
            children[:] = sorted(c for c in children if c not in LEFT_OUT)
            for name in sorted(names):
                if name.endswith((".rs", ".py")):
                    yield Path(directory, name)


class PosixReads(unittest.TestCase):
    def test_each_posix_read_in_production_code_is_listed_with_its_treatment(self):
        found = set()
        for path in production_sources():
            for literal in LITERAL.findall(path.read_text(encoding="utf-8", errors="replace")):
                found.add((path.relative_to(ROOT).as_posix(), literal))
        self.assertEqual(found, set(POSIX_READS))

    def test_the_pattern_finds_each_form(self):
        for text in ('File::open("/dev/urandom")', "open('/dev/random', 'rb')", 'read_dir("/proc/self/task")', 'Path::new("/proc")'):
            self.assertTrue(LITERAL.search(text), text)
        for text in ("// Windows has no /dev/urandom", '"/dev/null"', '"/process"', '"/dev/randomness-free"'):
            self.assertFalse(LITERAL.search(text), text)


class VmProbe(unittest.TestCase):
    """`fortisc vm --probe` samples threads only where /proc/self/task lists them; the exact counts decide."""

    def test_reads_a_sampled_and_an_unsampled_line(self):
        self.assertEqual(vm_probe.parse("probe: baseline 2 peak 3 launches 1 threads 1\nobserved: pool 1\n"), ((2, 3, 1, 1), "pool 1"))
        self.assertEqual(vm_probe.parse("probe: baseline unavailable peak unavailable launches 0 threads 0\nobserved: sync\n"),
                         ((None, None, 0, 0), "sync"))
        self.assertEqual(vm_probe.parse("observed: sync\n"), (None, "sync"))

    def test_the_exact_counts_decide_and_a_missing_sample_is_said(self):
        pool = ((2, 3, 1, 1), "pool 1")
        lines, ok = vm_probe.judge(((2, 2, 0, 0), "sync"), pool)
        self.assertTrue(ok)
        self.assertNotIn("unavailable", "\n".join(lines))
        self.assertFalse(vm_probe.judge(((2, 3, 0, 0), "sync"), pool)[1])  # a sampled thread above the baseline
        bare = ((None, None, 0, 0), "sync"), ((None, None, 1, 1), "pool 1")
        lines, ok = vm_probe.judge(*bare)
        self.assertTrue(ok)
        self.assertIn("sampled peak unavailable on this host", lines[0])
        self.assertEqual(lines[2], "vm probe: OK (no task thread without a launch; the exact counts alone, without a sample)")
        self.assertFalse(vm_probe.judge(((None, None, 0, 1), "sync"), bare[1])[1])  # a task thread without a launch


if __name__ == "__main__":
    unittest.main()
