"""Migration evidence must not hide changed output, missing tests or refusals."""
import support

import unittest
import random
import tempfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
import migration_check as migration
import gate


class Migration(unittest.TestCase):
    def test_checker_disagreement_is_not_a_preserved_rejection(self):
        replies = [SimpleNamespace(returncode=1, stdout='{"code":"E-TYP-010"}\n', stderr=""),
                   SimpleNamespace(returncode=1, stdout='{"code":"E-TYP-040"}\n', stderr="")]
        case = {"target": "a.ft", "files": {}}
        with tempfile.TemporaryDirectory() as temp, patch.object(migration, "command", side_effect=replies), \
                patch.object(migration, "install_tree", return_value=Path(temp) / "a.ft"):
            with self.assertRaisesRegex(ValueError, "checker disagreement"):
                migration.observe_version(case, Path(temp) / "before", "before", False)

    def test_pair_comparison_cannot_hide_changed_output_or_execution_kind(self):
        case = {"id": "example", "target": "a.ft", "changed": ["a.ft"], "files": {}}
        for changed in (False, True):
            def run(case, root, version, full_native):
                return {"stdout": "changed" if changed and version == "after" else "same"}, "executed"
            with patch.object(migration, "observe_version", side_effect=run):
                row = migration.check_case(case)
            self.assertEqual(row["ok"], not changed)
        with patch.object(migration, "observe_version", side_effect=lambda c, r, v, f: ({}, v)):
            self.assertFalse(migration.check_case(case)["ok"])

    def test_scheduling_preserves_every_case_and_starts_large_programs_first(self):
        rng = random.Random(795)
        cases = [{"id": str(i), "target": f"p{i}.ft", "files": {f"p{i}.ft": {"before": "x" * rng.randrange(1, 500)}}}
                 for i in range(30)]
        for _ in range(20):
            rng.shuffle(cases)
            ordered = migration.ordered_cases(cases)
            self.assertCountEqual([c["id"] for c in ordered], [c["id"] for c in cases])
            sizes = [len(c["files"][c["target"]]["before"]) for c in ordered]
            self.assertEqual(sizes, sorted(sizes, reverse=True))

    def test_isolated_interpreter_root_can_import_the_generated_library_parser(self):
        import sys
        case = {"target": "sample.ft", "files": {"sample.ft": {"before": "", "after": ""}}}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            migration.install_tree(root, case, "before")
            result = migration.command([sys.executable, "-I", "-c",
                "import sys; sys.path.insert(0, sys.argv[1]); "
                "from conformance.generated.fortis_parser import FortisParser; print(FortisParser.__name__)",
                root], cwd=root, seconds=10)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "FortisParser")

    def test_an_isolated_root_resolves_against_the_trees_vendored_crates(self):
        # without the tree's .cargo, cargo in the root used the machine's crates.io cache and rewrote compiler/Cargo.lock (D-2264)
        case = {"target": "sample.ft", "files": {"sample.ft": {"before": "", "after": ""}}}
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            migration.install_tree(root, case, "before")
            self.assertIn('directory = "compiler/vendor"', (root / ".cargo" / "config.toml").read_text(encoding="utf-8"))
            self.assertTrue((root / "compiler" / "vendor").is_dir())

    def test_ci_parallelism_reserves_a_core_for_each_version(self):
        for cores, expected in ((None, 1), (1, 1), (2, 1), (4, 2), (8, 4), (32, 4)):
            self.assertEqual(migration.default_workers(cores), expected)
        rng = random.Random(795)
        for cores in [rng.randrange(2, 100) for _ in range(100)]:
            workers = migration.default_workers(cores)
            self.assertLessEqual(workers * 2, cores)
            self.assertTrue(1 <= workers <= 4)

    def test_package_parts_keep_main_and_every_test_module_in_the_same_context(self):
        files = {"shop/src/app.ft": {"before": "func main() {}", "after": "func main() {}"},
                 "shop/src/a.ft": {"before": 'test "a" {}', "after": 'test "a" {}'},
                 "shop/src/b.ft": {"before": 'property "b" forall (n: Int) {}',
                                   "after": 'property "b" forall (n: Int) {}'}}
        case = {"id": "shop", "target": "shop", "changed": ["shop/src/a.ft"], "files": files}
        parts = migration.execution_parts([case])
        self.assertEqual(len(parts), 3)
        self.assertEqual(sum(p.get("run_main", True) for p in parts), 1)
        self.assertEqual({p["test_target"] for p in parts if "test_target" in p},
                         {"shop/src/a.ft", "shop/src/b.ft"})
        self.assertFalse(next(p for p in parts if p.get("run_main", True))["run_tests"])
        self.assertTrue(all(p["files"] is files and p["target"] == "shop" for p in parts))

    def test_module_execution_routes_each_backend_and_omits_the_main_entry(self):
        case = {"target": "shop", "test_target": "shop/src/a.ft", "run_main": False,
                "files": {"shop/src/a.ft": {"before": 'func main() {} test "a" {}'}}}
        calls = []
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "before"
            def run(args, **kwargs):
                args = list(map(str, args)); calls.append(args)
                if "check" in args:
                    return SimpleNamespace(returncode=0, stdout="", stderr="")
                self.assertFalse(any(mode in args for mode in ("run", "vm", "build")))
                if "native" in args:
                    binary = root / "build/native-prod/target/release/fx_test"
                    binary.parent.mkdir(parents=True)
                    binary.write_text("", encoding="utf-8", newline=""); binary.chmod(0o700)
                return SimpleNamespace(returncode=0, stdout='{"kind":"test-summary","passed":1,"failed":0}\n{"kind":"test-result","test":"a","status":"pass"}\n', stderr="")
            with patch.object(migration, "install_tree", return_value=root / "shop"), \
                    patch.object(migration, "command", side_effect=run):
                result, kind = migration.observe_version(case, root, "before", False)
            self.assertEqual(kind, "executed")
            for backend in ("interpreter", "vm", "native"):
                self.assertEqual(set(result[backend]), {"tests"})
            commands = [args for args in calls if "test" in args or "native" in args]
            self.assertEqual(len(commands), 3)
            self.assertTrue(all(str(root / "shop/src/a.ft") in args for args in commands))
        case["run_tests"] = False
        with tempfile.TemporaryDirectory() as temporary, patch.object(migration, "install_tree"), \
                patch.object(migration, "command", return_value=SimpleNamespace(returncode=0, stdout="", stderr="")) as run:
            result, kind = migration.observe_version(case, Path(temporary) / "before", "before", False)
            self.assertEqual(kind, "declarations")
            self.assertEqual(run.call_count, 2)

    def test_package_interpreter_entry_uses_the_package_test_budget(self):
        for target, expected in (("shop", 900), ("main.ft", 180)):
            path = target if target.endswith(".ft") else target + "/src/main.ft"
            case = {"target": target, "files": {path: {"before": "func main() {}"}}}
            runs = []
            with tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary) / "before"
                def run(args, **kwargs):
                    args = list(map(str, args))
                    if "build" in args:
                        Path(args[args.index("--out") + 1]).touch()
                    elif "check" not in args:
                        runs.append(kwargs["seconds"])
                    return SimpleNamespace(returncode=0, stdout="", stderr="")
                with patch.object(migration, "install_tree", return_value=root / target), \
                        patch.object(migration, "command", side_effect=run):
                    migration.observe_version(case, root, "before", False)
            self.assertEqual(runs, [expected, 180, 180])

    def test_seeded_shards_partition_every_execution_part_exactly_once(self):
        rng = random.Random(799)
        cases = [{"id": str(i), "target": f"p{i}.ft", "changed": [f"p{i}.ft"],
                  "files": {f"p{i}.ft": {"before": "x" * rng.randrange(1, 500), "after": ""}}}
                 for i in range(50)]
        for count in range(1, 9):
            groups = [migration.shard_cases(cases, part, count) for part in range(1, count + 1)]
            self.assertCountEqual([c["id"] for group in groups for c in group], [c["id"] for c in cases])
            rng.shuffle(cases)
            self.assertEqual(groups, [migration.shard_cases(cases, part, count) for part in range(1, count + 1)])
        for part, count in ((0, 2), (3, 2), (1, 0)):
            with self.assertRaises(ValueError): migration.shard_cases(cases, part, count)

    def test_snapshot_deduplication_preserves_each_package_context(self):
        pair = {"before": "original", "after": "formatted"}
        manifest = {"schema": 1, "cases": [{"id": "a", "files": {"a.ft": pair}},
                                            {"id": "b", "files": {"a.ft": pair, "b.ft": pair}}]}
        packed = migration.pack_manifest(manifest)
        self.assertEqual(len(packed["sources"]), 1)
        self.assertEqual(migration.unpack_manifest(packed), manifest)
        self.assertEqual(manifest["cases"][0]["files"]["a.ft"], pair)

    def test_compatibility_directories_are_never_migrated(self):
        for path in ("conformance/fmt/migrate/a.ft", "conformance/fmt/conversions/a.ft"):
            self.assertTrue(migration.preserve(path, "// accept\n"))

    def test_dependency_entry_and_legacy_identity_regressions_are_kept(self):
        for path in ("conformance/packages/caps.minter/src/lib.ft",
                     "conformance/packages/exec.conversion.derive.identity/src/app.ft"):
            self.assertTrue(migration.preserve(path, ""))

    def test_explicit_old_form_comments_are_preserved(self):
        for comment in ("// Old form remains accepted.", "// Legacy spelling regression.",
                        "// Retired conversion stays accepted.", "// Compatibility: old form."):
            self.assertTrue(migration.preserve("conformance/programs/a.ft", comment))

    def test_normal_program_is_migrated(self):
        self.assertFalse(migration.preserve("examples/a.ft", '// accept\nfunc main() {}\n'))

    def test_a_selected_migration_reaches_only_the_sources_its_rewrite_names(self):
        # v0.8's migration is the Decimal family alone (X-1180): sources without a call keep their layout.
        select = migration.re.compile(r"\bDecimal\.(add|sub|mul|div|rem)\s*\(")
        self.assertTrue(migration.selected("let s = Decimal.add(a, b) or fail\n", select))
        self.assertTrue(migration.selected("let q = Decimal.rem (a, b) or fail\n", select))
        for source in ("let s = a + b or fail\n", "let r = Decimal.round(a, 2, HalfEven)\n",
                       "let s = MyDecimal.add(a, b) or fail\n"):
            self.assertFalse(migration.selected(source, select), source)
        self.assertTrue(migration.selected("func main() {}\n", None))

    def test_a_selected_capture_formats_only_the_selected_sources(self):
        files = {"conformance/programs/a.ft": "let s = Decimal.add(a, b) or fail\n",
                 "conformance/programs/b.ft": "let  s = a\n"}
        formatted = []
        def command(args, **kwargs):
            if args[0] == "git":
                return SimpleNamespace(returncode=0, stdout="\0".join(files) + "\0", stderr="")
            path = str(args[-1])
            formatted.append(path)
            return SimpleNamespace(returncode=0, stdout="let s = a + b or fail\n", stderr="")
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            for name, text in files.items():
                (root / name).parent.mkdir(parents=True, exist_ok=True)
                (root / name).write_text(text, encoding="utf-8", newline="")
            with patch.object(migration, "ROOT", root), patch.object(migration, "MANIFEST", root / "m.json"), \
                    patch.object(migration, "command", side_effect=command):
                result = migration.capture(1, migration.re.compile(r"\bDecimal\.add\("))
            self.assertEqual(formatted, [str(root / "conformance/programs/a.ft")])
            self.assertEqual([c["id"] for c in result["cases"]], ["conformance/programs/a.ft"])
            self.assertEqual(result["select"], r"\bDecimal\.add\(")
            self.assertEqual((root / "conformance/programs/b.ft").read_text(encoding="utf-8"), "let  s = a\n")

    def test_inline_attached_examples_are_tests(self):
        self.assertEqual(migration.source_modes('func f() {}\nexamples { test "x" { expect true } }'), (False, True))

    def test_strings_and_methods_do_not_invent_an_entry_point(self):
        self.assertEqual(migration.source_modes('class Thing { func main(self) {} }\nconst text = "test and func main()"'), (False, False))

    def test_all_entry_modifiers_are_recognised(self):
        self.assertEqual(migration.source_modes('export try recovers func main() {}'), (True, False))

    def test_verified_reproductions_and_pinned_mutant_positions_are_preserved(self):
        self.assertTrue(migration.preserve("conformance/programs/exec_b5_d150_interp_temporary_order.ft", "func main() {}\n"))
        self.assertTrue(migration.preserve("conformance/programs/b5_reject_del49_d51_duplicate_import.ft", "func main() {}\n"))
        self.assertTrue(migration.preserve("conformance/testing/mutants/implicit.ft", "func main() {}\n"))
        self.assertFalse(migration.preserve("conformance/testing/budget.ft", "func main() {}\n"))

    def test_only_the_step_budget_fixtures_get_a_small_allowance(self):
        self.assertEqual(migration.step_allowance("conformance/testing/budget_unwinding.ft"), {"FORTIS_TEST_STEPS": migration.BUDGET_STEPS})
        self.assertEqual(migration.step_allowance("conformance/testing/budget.ft"), {"FORTIS_TEST_STEPS": migration.BUDGET_STEPS})
        self.assertEqual(migration.step_allowance("conformance/testing/modes.ft"), {})
        self.assertEqual(migration.step_allowance("conformance/programs/budget_x.ft"), {})

    def test_a_served_main_is_not_run_but_its_tests_are(self):
        served = 'export application Shop {\n  state: Shelf\n}\ntry func main(network: Network) {}\ntest "x" { expect true }'
        self.assertEqual(migration.source_modes(served), (False, True))
        self.assertEqual(migration.source_modes('class C { func application() {} }\nfunc main() {}'), (True, False))

    def test_package_members_keep_their_nearest_context(self):
        files = {"examples/shop/project.yaml": "", "examples/shop/src/app.ft": ""}
        self.assertEqual(migration.package_of("examples/shop/src/app.ft", files), "examples/shop")
        self.assertIsNone(migration.package_of("examples/shop/other.ft", files))

    def test_reduced_benchmark_workload_is_explicit_and_identical_for_both_forms(self):
        source = 'for i in 0..<500_000_000 { discard i }\n'
        self.assertEqual(migration.workload_source("benchmarks/fortis/loops.ft", source),
                         'for i in 0..<101 { discard i }\n')
        self.assertEqual(migration.workload_source("examples/a.ft", source), source)

    def test_gate_relative_origin_paths_keep_the_same_source_identity(self):
        roots = [migration.ROOT / "build/tmp/proof" / version for version in ("before", "after")]
        records = ['{"origin":{"file":"' + str(root.relative_to(migration.ROOT)) +
                   '/src/main.ft"},"payload":{"line":7}}' for root in roots]
        results = [migration.normalise_root(record, root) for record, root in zip(records, roots)]
        self.assertEqual(results[0], results[1])
        self.assertIn('"file":"<root>/src/main.ft"', results[0])
        self.assertIn('"line":7', results[0])
        self.assertNotEqual(results[0], migration.normalise_root(records[1].replace('main.ft', 'other.ft'), roots[1]))

    def test_root_normalisation_handles_external_temporary_directories(self):
        root = Path("/tmp/fortis-proof/before")
        self.assertEqual(migration.normalise_root(str(root) + "/app.ft", root), "<root>/app.ft")
        self.assertEqual(migration.normalise_root("relative/app.ft", root), "relative/app.ft")

    def test_positions_do_not_change_runtime_meaning(self):
        a = {"kind": "runtime-failure", "code": "app.bad", "line": 2, "column": 3,
             "payload": {"line": 7}, "message": "bad row"}
        b = dict(a, line=10, column=8)
        self.assertEqual(migration.runtime_record(a), migration.runtime_record(b))
        b["payload"] = {"line": 8}
        self.assertNotEqual(migration.runtime_record(a), migration.runtime_record(b))

    def test_a_failure_origin_line_moves_with_the_source(self):
        # D-57.3: the origin's line is a position; its function and module are meaning
        a = {"kind": "runtime-failure", "code": "app.bad", "payload": {},
             "origin": {"file": "src/app.ft", "function": "load", "line": 4, "module": "app.main"}}
        b = dict(a, origin=dict(a["origin"], line=9))
        self.assertEqual(migration.runtime_record(a), migration.runtime_record(b))
        for key, value in (("function", "save"), ("module", "app.other")):
            self.assertNotEqual(migration.runtime_record(a), migration.runtime_record(dict(a, origin=dict(a["origin"], **{key: value}))))

    def test_test_status_names_cases_and_typed_values_are_kept(self):
        a = {"kind": "test-result", "test": "check", "case": 2, "status": "pass",
             "evidence": {"line": 2, "actual": 3, "expected": 3}}
        for field, value in (("test", "other"), ("case", 3), ("status", "fail")):
            self.assertNotEqual(migration.runtime_record(a), migration.runtime_record(dict(a, **{field: value})))
        b = dict(a, evidence={"line": 10, "actual": 3, "expected": 3})
        self.assertEqual(migration.runtime_record(a), migration.runtime_record(b))
        b["evidence"]["actual"] = 4
        self.assertNotEqual(migration.runtime_record(a), migration.runtime_record(b))

    def test_property_inputs_and_shrinking_survive_position_normalisation(self):
        a = {"kind": "property-failure", "original": {"n": 38}, "minimal": {"n": 10},
             "seed": "12", "budget_ended": False, "evidence": {"actual": False, "line": 7, "column": 46}}
        b = dict(a, evidence={"actual": False, "line": 7, "column": 44})
        self.assertEqual(migration.runtime_record(a), migration.runtime_record(b))
        for key, value in (("original", {"n": 39}), ("minimal", {"n": 9}), ("budget_ended", True)):
            self.assertNotEqual(migration.runtime_record(a), migration.runtime_record(dict(b, **{key: value})))

    def test_missing_native_execution_is_not_an_empty_success(self):
        with self.assertRaises(ValueError):
            migration.observation("native", 0, "observed: refused:E-TYP-040\n", "", False)

    def test_raw_stdout_is_not_split_at_pipe(self):
        result = migration.observation("vm", 0, "tea | cake\n\n", "trace: \n", False)
        self.assertEqual(result["stdout"], "tea | cake\n\n")

    def test_program_json_stdout_is_not_a_diagnostic_record(self):
        output = '{not JSON}\n{"kind":"runtime-failure","code":"printed.data"}\n'
        result = migration.observation("native", 0, output, "", False)
        self.assertEqual(result["stdout"], output)
        self.assertEqual(result["records"], [])

    def test_test_output_and_non_record_stderr_are_compared(self):
        record = '{"kind":"test-result","test":"x","status":"pass"}\n'
        a = migration.observation("native", 0, "printed\n", record + "diagnostic\n", True)
        b = migration.observation("native", 0, "different\n", record + "diagnostic\n", True)
        self.assertNotEqual(a, b)
        self.assertEqual(a["stderr"], "diagnostic\n")

    def test_malformed_record_and_absent_test_results_fail(self):
        for output in ('record: {broken}\n', 'observed: 0 passed, 0 failed\n'):
            with self.assertRaises(ValueError):
                migration.observation("native", 0, output, "", True)

    def test_long_migration_step_has_a_scheduling_budget(self):
        # a measured duration, CI's own (gate.py --timings-from), not the planner's default for an unknown step; it
        # was 7,059 s at v0.2 and is 365 s at v1.0 (D-2198), so the test holds the entry, not a number
        import json
        timings = json.loads(Path(gate.TIMINGS).read_text(encoding="utf-8"))
        self.assertIn("migration", timings["full"])
        self.assertGreater(timings["full"]["migration"], 0)

    def test_gate_reserves_complete_migration_proof_for_release(self):
        self.assertNotIn("migration", [s[0] for s in gate.tier_steps("quick")])
        self.assertIn("migration", gate.QUICK_SKIPS)
        self.assertIn("migration", [s[0] for s in gate.tier_steps("full")])
        self.assertNotIn("migration", gate.QUICK_FORMS)
        # it builds natively, so never beside the build check, which deletes the shared runtimes (D-2265)
        self.assertLess(gate.PHASE_OF.get("migration", gate.INDEPENDENT), gate.PHASE_OF["build"])
        quick = gate.plan_shards("quick", 14, 3, 100)
        self.assertFalse(any(name.startswith("migration") for shard in quick
                             for name, _, _, _ in shard))
        # the full tier runs the whole proof once: the step itself, or every one of its parts (at most SPLIT_MAX),
        # as many as its measured duration asks for (D-2198)
        shards = gate.plan_shards("full", 14, 3, 100)
        parts = [name for shard in shards for name, _, _, role in shard
                 if name.split("[")[0] == "migration" and role == "own"]
        if parts != ["migration"]:
            k = len(parts)
            self.assertLessEqual(k, gate.SPLIT_MAX["migration"])
            self.assertEqual(sorted(parts), sorted(f"migration[{i}/{k}]" for i in range(1, k + 1)))
