"""native_check.py runs its checks in lanes at once (LANES). A program's native crate is named after its file
(build/native-prod/fx_<stem> for `fortisc native`, build/native-build/fb_<stem> for `fortisc build`), so two lanes must
never build programs of the same name: this holds every lane's names apart, over the repository's inputs, with the
corpus lane's taken as every corpus program (more than it builds). A new fixture that breaks it fails here, not by a
race in the gate."""
import contextlib
import io
import json
import os
import tempfile
import unittest
from unittest import mock

from support import ROOT
import data_review_check
import native_check


def crate(stem):
    return "".join(c.lower() if c.isalnum() else "_" for c in stem)


def stems(directory, suffix=".ft"):
    return {crate(f[:-len(suffix)]) for f in os.listdir(os.path.join(ROOT, directory)) if f.endswith(suffix)}


def lanes():
    """Each lane's crate names, by `native` (fx_) and `build` (fb_)."""
    review = json.load(open(os.path.join(ROOT, "tests/cases/runtime/review_round2.json"), encoding="utf-8"))
    corpus = stems("conformance/programs") | stems("conformance/corpus")
    web_native = {crate("main")} | {crate(os.path.splitext(os.path.basename(r["input"]["fixture"]))[0]) for r in review}
    return {
        "corpus": {"fx": corpus | web_native, "fb": {crate(n) for n in ("passwords", "main", "authenticator-ownership")}},
        "optional": {"fx": {crate(c["name"]) for c in json.load(open(os.path.join(ROOT, "tests/cases/runtime/optional_layers.json"), encoding="utf-8"))}, "fb": set()},
        "output": {"fx": set(), "fb": {crate(v) for v in ("progress", "diagnostics", "telemetry", "cancellation")}},
        "config": {"fx": stems("conformance/config"), "fb": stems("conformance/config")},
        "data": {"fx": set(), "fb": {crate(f) for f, _ in data_review_check.FIXTURE_CAUSES}},
        "parallel": {"fx": set(), "fb": stems("tests/fixtures/parallel")},
    }


class Lanes(unittest.TestCase):
    def test_no_two_lanes_build_a_crate_of_the_same_name(self):
        got = lanes()
        self.assertEqual(set(got), set(native_check.LANES))
        names = sorted(got)
        for i, a in enumerate(names):
            for b in names[i + 1:]:
                for kind in ("fx", "fb"):
                    with self.subTest(a=a, b=b, kind=kind):
                        self.assertEqual(got[a][kind] & got[b][kind], set())

    def test_a_lane_keeps_what_its_checks_print(self):
        def check():
            print("a line")
            return [{"agree": True}]
        self.assertEqual(native_check.captured(check), ([{"agree": True}], "a line\n"))

    def test_only_the_selected_checks_run(self):
        with mock.patch.object(native_check, "optional_layer_cases", return_value=[]) as optional:
            self.assertEqual(native_check.run_lane(("optional", "output", [], [], [], native_check.CHECKS)), {})
            optional.assert_not_called()
            self.assertEqual(native_check.run_lane(("optional", None, [], [], [], native_check.CHECKS)), {"optional": ([], "")})
            # a part of the step runs the checks dealt to it, and no other
            self.assertEqual(native_check.run_lane(("optional", None, [], [], [], ("html",))), {})

    def test_the_html_harness_is_built_here_unless_the_toolchain_was_delivered(self):
        import html_render_check
        with tempfile.TemporaryDirectory() as tree:
            built = os.path.join(tree, "compiler", "target", "release", "examples", "html_evidence")
            delivered = {"FORTIS_DELIVERED_TOOLCHAIN": "1"}
            # no harness came with the toolchain: Cargo builds it
            self.assertEqual(html_render_check.harness_command(tree, delivered)[:2], ["cargo", "run"])
            os.makedirs(os.path.dirname(built))
            open(built, "w", encoding="utf-8", newline="").close()
            self.assertEqual([os.path.normpath(a) for a in html_render_check.harness_command(tree, delivered)], [built, tree])
            # a local build's harness may be older than its source: Cargo decides
            local = html_render_check.harness_command(tree, {})
            self.assertEqual((local[:2], local[-2:]), (["cargo", "run"], ["--", tree]))

    def test_the_parts_of_the_step_are_the_whole_step(self):
        programs = [f"p{i}" for i in range(23)]
        for k in (1, 2, 3, 7):
            for items in (programs, native_check.CHECKS):
                parts = [native_check.dealt(items, j, k) for j in range(1, k + 1)]
                self.assertEqual(sorted(x for part in parts for x in part), sorted(items))
                self.assertLessEqual(max(map(len, parts)) - min(map(len, parts)), 1)
        # in a cold checkout each of these builds runtimes of its own: no two in one part of three
        parts = [native_check.dealt(native_check.CHECKS, j, 3) for j in (1, 2, 3)]
        self.assertEqual([len(set(p) & {"html", "web_security", "config"}) for p in parts], [1, 1, 1])
        self.assertEqual(native_check.shard(["--json"]), (1, 1))
        self.assertEqual(native_check.shard(["--shard", "2/3"]), (2, 3))
        for bad in ("0/2", "3/2", "x", "1/0"):
            with self.assertRaises(SystemExit):
                native_check.shard(["--shard", bad])


if __name__ == "__main__":
    unittest.main()
