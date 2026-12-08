"""A package check converges each module's effect summaries once per session (checker/typer.py `keep_converged`,
`converged_effects`; D-2238): a later module's check takes the summaries an earlier check converged for a module that
does not depend on it, its records and summaries are the ones a fresh convergence gives (FORTIS_EFFECT_SHARE_VERIFY=1
converges every module afresh and compares), and the verify mode refuses kept summaries that differ."""
import os
import unittest
from unittest import mock

from support import ROOT
from checker import check
from checker.typer import EFFECT_SHARE_VERIFY_ENV, Typer
import resolve

# a diamond of three modules, and a package whose modules apply each other's mixins
FIXTURES = [ROOT / "tests" / "fixtures" / "effects" / "worklist", ROOT / "conformance" / "packages" / "exec.mixin.lexical"]


def package_check(fixture, verify=False):
    """The package's records, each module's summaries as its check left them, and the units each check ran."""
    from mopup.test_checker import LIB
    ps = resolve.PackageSet(str(fixture), str(fixture.parent), LIB.rec)
    original, runs = Typer.run, []

    def observed(typer, tree):
        records = original(typer, tree)
        runs.append((typer.module, {label: (s.semantic_key(), sorted((e, t.line, t.col) for e, t in s.sites.items()))
                                    for label, s in typer.summaries.items()}, dict(typer.summary_evaluations)))
        return records

    env = {EFFECT_SHARE_VERIFY_ENV: "1"} if verify else {}
    with mock.patch.object(Typer, "run", observed), mock.patch.dict(os.environ, env):
        records = check.check_package_set(ps)
    return records, runs


class SharedSummaries(unittest.TestCase):
    def test_a_package_check_gives_what_fresh_convergence_gives_with_less_work(self):
        for fixture in FIXTURES:
            with self.subTest(fixture=fixture.name):
                shared, shared_runs = package_check(fixture)
                fresh, fresh_runs = package_check(fixture, verify=True)    # also compares every kept module
                self.assertEqual(shared, fresh)
                self.assertEqual([(m, s) for m, s, _ in shared_runs], [(m, s) for m, s, _ in fresh_runs])
                others = lambda runs: sum(n for m, _, ev in runs for (home, _u), n in ev.items() if home != m)
                self.assertLessEqual(others(shared_runs), others(fresh_runs))
                if fixture == FIXTURES[0]:
                    self.assertLess(others(shared_runs), others(fresh_runs))

    def test_the_verify_mode_refuses_kept_summaries_that_differ(self):
        from mopup.test_checker import LIB
        fixture = FIXTURES[0]
        ps = resolve.PackageSet(str(fixture), str(fixture.parent), LIB.rec)
        original = Typer.keep_converged

        def tampered(typer, work, jobs, contexts, root, kept):
            original(typer, work, jobs, contexts, root, kept)
            for _home, summaries, _depends in kept.values():
                for summary in summaries.values():
                    summary.effects["io"] = "proved"            # a kept summary no fresh convergence gives
        with mock.patch.object(Typer, "keep_converged", tampered), \
                mock.patch.dict(os.environ, {EFFECT_SHARE_VERIFY_ENV: "1"}):
            with self.assertRaises(AssertionError):
                check.check_package_set(ps)

    def test_a_module_that_depends_on_the_checked_module_is_never_taken(self):
        from mopup.test_checker import LIB
        fixture = FIXTURES[0]
        ps = resolve.PackageSet(str(fixture), str(fixture.parent), LIB.rec)
        original, taken = Typer.converged_effects, []

        def observed(typer, key, package):
            got = original(typer, key, package)
            if got is not None:
                root, kept, _ = typer.effect_shared
                taken.append((root, kept[key][2]))
            return got
        with mock.patch.object(Typer, "converged_effects", observed):
            check.check_package_set(ps)
        self.assertTrue(taken)
        self.assertTrue(all(root not in depends for root, depends in taken))


if __name__ == "__main__":
    unittest.main()
