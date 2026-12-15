"""The release build's warnings (D-2385; conformance/tools/build_warnings.py): which of cargo's messages are warnings, and
where one fails the check. A newer Rust, or another host, only reports them, so neither can fail a release."""
import json
import unittest

from support import ROOT
from conformance.tools import build_warnings


def message(level="warning", spans=({"file_name": "a.rs"},), rendered="warning: unused\n"):
    return json.dumps({"reason": "compiler-message", "message": {"level": level, "spans": list(spans), "rendered": rendered, "message": "unused"}})


class Warnings(unittest.TestCase):
    def test_a_warning_is_found_once(self):
        artifact = json.dumps({"reason": "compiler-artifact", "fresh": True})
        out = "\n".join([artifact, message(), message(), message(rendered="warning: dead code\n"), message("error"),
                         message(spans=(), rendered="warning: 2 warnings emitted\n"), "not a message"])
        self.assertEqual(build_warnings.warnings(out), ["warning: unused", "warning: dead code"])

    def test_only_a_known_rust_on_linux_fails(self):
        major, minor = build_warnings.RUST
        for rust, host, status in (((major, minor), "linux", 1), ((major, minor - 1), "linux", 1), ((major, minor + 1), "linux", 0),
                                   ((major + 1, 0), "linux", 0), (None, "linux", 0), ((major, minor), "darwin", 0), ((major, minor), "win32", 0)):
            with self.subTest(rust=rust, host=host):
                self.assertEqual(build_warnings.verdict(["warning: unused"], rust, host)[0], status)
                self.assertEqual(build_warnings.verdict([], rust, host)[0], 0)

    def test_the_version_is_read(self):
        self.assertEqual(build_warnings.version("rustc 1.99.1 (58cf8f9c3 2026-10-13)\n"), (1, 99))
        self.assertIsNone(build_warnings.version("sh: rustc: not found"))

    def test_both_tiers_judge_the_release_build(self):
        from conformance.tools import gate
        for tier in ("quick", "full"):
            command = next(cmd for name, cmd, _ in gate.tier_steps(tier) if name == "cargo-build-release")
            self.assertIn("cargo build --release && python3 -I ../conformance/tools/build_warnings.py", command)
        self.assertTrue((ROOT / "conformance" / "tools" / "build_warnings.py").is_file())


if __name__ == "__main__":
    unittest.main()
