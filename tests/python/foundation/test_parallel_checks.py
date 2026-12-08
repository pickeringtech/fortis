"""The checks that run their fixtures in worker processes (conformance/tools/parallel.py) give, case by case, what
they give in this process, and keep their reports in fixture order: execute_check, checker_check, frontend_check,
genparser_check and features_check."""
import contextlib
import io
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

from support import ROOT

import parallel

PROGRAMS = ["conformance/programs/exec_rc2_r5_array_hex.ft", "conformance/programs/exec_hello.ft",
            "conformance/programs/exec_rc1_module_import.ft"]


class Execute(unittest.TestCase):
    def test_results_and_lines_are_those_of_one_job(self):
        import execute_check
        tmp = tempfile.mkdtemp(prefix="fortis-execute-test-")
        try:
            for p in PROGRAMS:
                shutil.copy(os.path.join(ROOT, p), tmp)
            # a reject fixture tagged runtime, refused in its place between the others
            with open(os.path.join(tmp, "exec_m_reject.ft"), "w", encoding="utf-8", newline="") as f:
                f.write("// reject: E-OWN-020\n// requires: runtime\nexport func main(args: List[String]) Void {}\n")
            outputs = []
            for jobs in ("1", "3"):
                buf = io.StringIO()
                with patch.object(execute_check, "PROGRAMS", tmp), contextlib.redirect_stdout(buf):
                    code = execute_check.main(["--jobs", jobs])
                outputs.append((code, buf.getvalue()))
            self.assertEqual(outputs[0], outputs[1])
            lines = outputs[0][1].splitlines()
            self.assertEqual([l.split()[1].rstrip(":") for l in lines if l.startswith(("PASS", "FAIL"))],
                             ["exec_hello.ft", "exec_m_reject.ft", "exec_rc1_module_import.ft", "exec_rc2_r5_array_hex.ft"])
            self.assertEqual(outputs[0][0], 1)          # the reject fixture is a failure
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_a_worker_returns_plain_values(self):
        import execute_check
        observed, reports, trace = execute_check.execute_one(os.path.join(ROOT, PROGRAMS[1]))
        self.assertIsInstance(observed, str)
        self.assertIsInstance(reports, list)
        self.assertIsInstance(trace, list)


class Checker(unittest.TestCase):
    def test_records_in_workers_equal_this_process(self):
        import checker_check
        paths = PROGRAMS + ["conformance/corpus/LR-2-01.ft", "conformance/programs/fun_kind_too_weak.ft"]
        here = [checker_check.records_of(p) for p in paths]
        self.assertTrue(any(here))                      # the rejected fixture has records
        self.assertEqual(parallel.run_all(checker_check.records_of, paths, 3, processes=True), here)


class Frontend(unittest.TestCase):
    def test_reference_cases_in_workers_equal_this_process(self):
        import frontend_check
        cases = [("fixture", "conformance/corpus/LR-2-01.ft", False, None),
                 ("fixture", "conformance/programs/fun_kind_too_weak.ft", False, None),
                 ("package", "acme.app"), ("deep", "conformance/programs/exec_hello.ft", False),
                 ("deep", sorted(os.path.join("conformance/ambiguity", f) for f in os.listdir(os.path.join(ROOT, "conformance/ambiguity")))[0], True)]
        corrections = os.path.join(ROOT, "conformance", "corrections")
        if os.path.isdir(corrections):
            cases.append(("correction", "conformance/corrections/" + sorted(f for f in os.listdir(corrections) if f.endswith(".ft"))[0]))
        here = [frontend_check.reference_case(c) for c in cases]
        self.assertEqual(parallel.run_all(frontend_check.reference_case, cases, 3, processes=True), here)
        deep = here[3]
        self.assertEqual(set(deep), {"tree", "generated_same", "summaries", "summaries_text", "rows", "decl_ir", "cfgs"})
        self.assertTrue(here[4] is None or set(here[4]) == {"tree", "generated_same"})


class GenParser(unittest.TestCase):
    def test_agreement_in_workers_equals_this_process_and_timing_keeps_the_unrounded_median(self):
        import json
        import genparser_check
        syntax = json.load(open(os.path.join(ROOT, "conformance", "results.json"), encoding="utf-8"))["results"][:6]
        here = [genparser_check.agreement(r) for r in syntax]
        self.assertEqual(parallel.run_all(genparser_check.agreement, syntax, 3, processes=True), here)
        row, med = genparser_check.timing((here[0], syntax[0]))
        self.assertEqual(row["median_ms"], round(med, 2))

    def test_a_judged_timing_run_times_in_this_process_alone(self):
        import genparser_check
        calls = []
        real = parallel.run_all

        def spy(fn, items, jobs, processes=False, on_start=None):
            calls.append((fn.__name__, jobs))
            return real(fn, list(items)[:3] if fn.__name__ == "agreement" else items, 1, processes)
        out = os.path.join(ROOT, "conformance", "generated", "check.json")
        before = open(out, "rb").read() if os.path.exists(out) else None
        try:
            with patch.object(parallel, "run_all", spy), patch.dict(os.environ, {"FORTIS_PARSER_TIMING": "1"}), \
                    contextlib.redirect_stdout(io.StringIO()):
                genparser_check.main(["--jobs", "4"])
        finally:
            if before is not None:
                with open(out, "wb") as f:
                    f.write(before)
        self.assertEqual(calls, [("agreement", 4), ("timing", 1)])


class Features(unittest.TestCase):
    def test_a_child_with_its_output_in_files_reads_as_subprocess_run(self):
        import features_check
        tmp = tempfile.mkdtemp(prefix="fortis-features-test-")
        try:
            out = open(os.path.join(tmp, "o"), "w+", encoding="utf-8")
            err = open(os.path.join(tmp, "e"), "w+", encoding="utf-8")
            cmd = [sys.executable, "-I", "-c", "import sys; print('a'); print('b', file=sys.stderr); sys.exit(3)"]
            got = features_check.finished(subprocess.Popen(cmd, stdout=out, stderr=err), out, err)
            want = subprocess.run(cmd, capture_output=True, text=True, encoding="utf-8")
            self.assertEqual((got.returncode, got.stdout, got.stderr), (want.returncode, want.stdout, want.stderr))
        finally:
            shutil.rmtree(tmp, ignore_errors=True)

    def test_the_corpus_is_sorted_and_relative(self):
        import features_check
        corpus = features_check.corpus_files()
        self.assertEqual(corpus, sorted(corpus))
        self.assertTrue(all(not os.path.isabs(p) and p.endswith(".ft") for p in corpus))


class View(unittest.TestCase):
    def test_reference_answers_in_workers_equal_this_process(self):
        import view_check
        queries = ("pure", "async", "aspect:get")
        cases = [(p, queries) for p in ("examples/apps/orders/src/pricing.ft", PROGRAMS[1], "conformance/corpus/LR-2-01.ft")]
        here = [view_check.reference_answers(c) for c in cases]
        self.assertEqual(parallel.run_all(view_check.reference_answers, cases, 3, processes=True), here)
        self.assertTrue(all(set(a) == set(queries) for a in here if a is not None))


if __name__ == "__main__":
    unittest.main()
