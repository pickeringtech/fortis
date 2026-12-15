"""DEL-44: the release record's DW-08 (X-963's tier-1 hosts, X-1236), DW-10, PROG-NFR-16 and DW-02 items."""
import json
import os
import tempfile
import unittest

import support  # noqa: F401  (puts conformance/tools on the path)
import release_record as rec

HEAD = "a" * 40
SCRATCH = os.path.join(rec.ROOT, "build", "tests")


def write(path, text):
    with open(path, "w", encoding="utf-8", newline="") as fh:
        fh.write(text)


# the inventory these tests give judge_host: a tier of four steps
INVENTORY = ["unit", "lock", "cargo-test", "acceptance-a2"]
LINUX = {"system": "Linux", "machine": "x86_64"}
MAC = {"system": "Darwin", "machine": "arm64"}


def report(tier="quick", verdict="PASS", commit=HEAD, thorough=False, steps=(("unit", "pass"), ("lock", "pass"), ("cargo-test", "pass"), ("acceptance-a2", "pass")),
           host=None, **extra):
    """A gate report; a step is (name, status) or (name, status, reason), the reason the first line of its tail."""
    return dict({"commit": commit, "tier": tier, "verdict": verdict, "thorough": thorough, "host": host or LINUX,
                 "steps": [dict({"step": s[0], "status": s[1]}, **({"tail": [s[2]]} if len(s) > 2 else {})) for s in steps]}, **extra)


LOCK_QUICK = "quick tier: the lockfile check"


def judge(host, tier, reports, head=HEAD):
    return rec.judge_host(host, tier, reports, head, INVENTORY)


class Library(unittest.TestCase):
    def test_only_a_directory_is_a_package(self):
        # PROG-FND-07 is held when the library holds the core package alone: its README is no kit, another directory is
        os.makedirs(SCRATCH, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=SCRATCH) as folder:
            os.mkdir(os.path.join(folder, "fortis"))
            write(os.path.join(folder, "README.md"), "# The library\n")
            self.assertEqual(rec.library_packages(folder), ["fortis"])
            os.mkdir(os.path.join(folder, "acme.kit"))
            self.assertEqual(rec.library_packages(folder), ["acme.kit", "fortis"])
        self.assertEqual(rec.library_packages(os.path.join(rec.ROOT, "library")), ["fortis"])


class Hosts(unittest.TestCase):
    def test_the_hosts_of_x1348(self):
        self.assertEqual(rec.TIER1, {"linux-x86_64": "full", "linux-arm64": "quick", "macos-arm64": "build"})

    def test_a_host_verified_by_the_build_and_the_cargo_tests(self):
        good = {"schema": "fortis.tier1/v1", "mode": "build", "commit": HEAD, "verdict": "PASS", "system": "Darwin", "machine": "arm64",
                "checks": [{"check": "cargo-build", "status": "pass"}, {"check": "cargo-test", "status": "pass"}]}
        self.assertEqual(judge("macos-arm64", "build", [good]), (True, "macos-arm64 (build): PASS, the build and every Cargo test"))
        for change, want in (({"commit": "b" * 40}, "not " + HEAD[:12]), ({"verdict": "FAIL"}, "verdict FAIL"), ({"mode": "quick"}, "the quick mode"),
                             ({"schema": "other"}, "the build mode"), ({"system": "Linux"}, "Linux arm64, not macos-arm64"), ({"machine": "x86_64"}, "not macos-arm64"),
                             ({"checks": good["checks"][:1]}, "cargo-test not run"), ({"checks": []}, "cargo-build not run"),
                             ({"checks": [good["checks"][0], {"check": "cargo-test", "status": "timeout"}]}, "cargo-test timeout")):
            ok, detail = judge("macos-arm64", "build", [dict(good, **change)])
            self.assertFalse(ok, change)
            self.assertIn(want, detail)
        for reports in ([], [good, good], [report(host=MAC)]):      # none, two, and a gate's report
            self.assertFalse(judge("macos-arm64", "build", reports)[0])

    def test_quick_host_passes(self):
        ok, detail = judge("macos-arm64", "quick", [report(steps=(("unit", "pass"), ("cargo-test", "pass"), ("acceptance-a2", "pass"), ("lock", "skipped", LOCK_QUICK)), host=MAC)], HEAD)
        self.assertTrue(ok, detail)
        self.assertIn("skipped lock", detail)

    def test_no_report(self):
        ok, detail = judge("windows-x86_64", "quick", [], HEAD)
        self.assertFalse(ok)
        self.assertIn("no gate report", detail)

    def test_each_problem_is_named(self):
        cases = [(report(commit="b" * 40), "not " + HEAD[:12]), (report(tier="full"), "full tier"), (report(verdict="FAIL"), "verdict FAIL"),
                 (report(steps=(("unit", "pass"), ("lock", "pass"), ("acceptance-a2", "pass"))), "cargo-test not run"),
                 (report(steps=(("unit", "pass"), ("lock", "pass"), ("cargo-test", "pass"), ("acceptance-a2", "fail"))), "acceptance-a2 fail")]
        for r, want in cases:
            r["host"] = {"system": "Linux", "machine": "aarch64"}
            ok, detail = judge("linux-arm64", "quick", [r], HEAD)
            self.assertFalse(ok, want)
            self.assertIn(want, detail)

    def test_full_tier_needs_thorough(self):
        self.assertFalse(judge("linux-x86_64", "full", [report(tier="full")], HEAD)[0])
        self.assertTrue(judge("linux-x86_64", "full", [report(tier="full", thorough=True)], HEAD)[0])

    def test_sharded_run(self):
        shards = [report(tier="full", thorough=True, steps=(("unit", "pass"), ("cargo-test", "pass")), shard="1/2"),
                  report(tier="full", thorough=True, steps=(("lock", "pass"), ("acceptance-a2", "pass")), shard="2/2"),
                  {"tier": "full", "verdict": "PASS", "problems": [], "shards": ["a.json", "b.json"], "unit": {"commit": HEAD}}]
        self.assertTrue(judge("linux-x86_64", "full", shards, HEAD)[0])
        self.assertEqual(rec.report_steps(shards), {"unit": "pass", "cargo-test": "pass", "lock": "pass", "acceptance-a2": "pass"})

    # codex 6: a partial gate, an `--only` run, is no host's verification; nor a report from another machine
    def test_every_step_of_the_tier_is_accounted_for(self):
        partial = report(steps=(("cargo-test", "pass"), ("acceptance-a2", "pass")))
        ok, detail = judge("linux-x86_64", "quick", [dict(partial, tier="quick")], HEAD)
        self.assertFalse(ok)
        self.assertIn("2 steps of the quick tier not run (unit, lock)", detail)
        failed = report(steps=(("unit", "pass"), ("lock", "fail"), ("cargo-test", "pass"), ("acceptance-a2", "pass")), verdict="PASS")
        self.assertIn("lock fail", judge("linux-x86_64", "quick", [failed], HEAD)[1])

    def test_the_inventory_is_the_gates(self):
        import gate
        self.assertEqual(rec.tier_inventory("quick"), [n for n, _, _ in gate.tier_steps("quick")])
        self.assertIn("cargo-test", rec.tier_inventory("full"))

    def test_bound_to_the_host(self):
        for host, want in ((MAC, "Darwin arm64, not windows-x86_64"), ({}, "no named system"), ({"system": "Windows", "machine": "ARM64"}, "not windows-x86_64")):
            ok, detail = judge("windows-x86_64", "quick", [dict(report(), host=host)], HEAD)
            self.assertFalse(ok, host)
            self.assertIn(want, detail)
        self.assertTrue(judge("windows-x86_64", "quick", [report(host={"system": "Windows", "machine": "AMD64"})], HEAD)[0])

    def test_a_change_plan_narrows_the_run(self):
        ok, detail = judge("linux-arm64", "quick", [report(host={"system": "Linux", "machine": "aarch64"}, plan={"tier": "quick"})], HEAD)
        self.assertFalse(ok)
        self.assertIn("change plan", detail)

    def test_a_skipped_part_is_a_part_not_passed(self):
        steps = [{"steps": [{"step": f"docset[{i}/3]", "status": "pass" if i != 2 else "skipped", "tail": ["x"]} for i in (1, 2, 3)]}]
        self.assertTrue(rec.report_steps(steps)["docset"].startswith("1 of 3 parts not passed (docset[2/3])"))

    def test_a_split_step_needs_every_part(self):
        steps = [{"steps": [{"step": "docset[1/3]", "status": "pass"}, {"step": "docset[3/3]", "status": "pass"}]}]
        self.assertTrue(rec.report_steps(steps)["docset"].startswith("1 of 3 parts not passed (docset[2/3])"))
        steps[0]["steps"].append({"step": "docset[2/3]", "status": "pass"})
        self.assertEqual(rec.report_steps(steps)["docset"], "pass")

    def test_reports_from_a_file_or_a_directory(self):
        os.makedirs(SCRATCH, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=SCRATCH) as tmp:
            self.assertEqual(rec.host_reports("macos-arm64", tmp), [])
            write(os.path.join(tmp, "macos-arm64.json"), json.dumps(report()))
            os.makedirs(os.path.join(tmp, "linux-x86_64"))
            for i in (1, 2):
                write(os.path.join(tmp, "linux-x86_64", f"shard{i}.json"), json.dumps(report(tier="full", shard=f"{i}/2")))
            write(os.path.join(tmp, "linux-arm64.json"), "{not json")
            self.assertEqual(len(rec.host_reports("macos-arm64", tmp)), 1)
            self.assertEqual([r["shard"] for r in rec.host_reports("linux-x86_64", tmp)], ["1/2", "2/2"])
            self.assertTrue(rec.host_reports("linux-arm64", tmp)[0]["verdict"].startswith("unreadable"))


class Skips(unittest.TestCase):
    """X-1340 (v1.0 review round 2, codex 5): a step a host's report skips counts only where the host and the tier
    permit it, with the reason the gate gives it; every other step of the tier must pass."""

    def full(self, skip, reason=None):
        inv = rec.tier_inventory("full")
        steps = [(n, "pass") if n not in skip else ((n, "skipped", reason) if reason else (n, "skipped")) for n in inv]
        return rec.judge_host("linux-x86_64", "full", [report(tier="full", thorough=True, steps=steps)], HEAD, inv)

    def test_a_full_gate_of_skips_is_refused(self):
        # codex 5: every step but cargo-test and acceptance-a2 skipped, without reasons
        inv = rec.tier_inventory("full")
        ok, detail = self.full([n for n in inv if n not in rec.TIER1_STEPS])
        self.assertFalse(ok)
        self.assertIn(f"{len(inv) - 2} steps skipped that the full tier on linux-x86_64 must run (unit, ", detail)

    def test_the_full_tier_on_linux_permits_no_skip(self):
        for step in ("unit", "native", "parity", "stability", "lock", "plan", "migration"):
            for reason in (None, "quick tier: the lockfile check", "platform linux: none", "docs/delivery/tools/plan_check.py is a maintainers' planning tool and is not in this checkout"):
                ok, detail = self.full([step], reason)
                self.assertFalse(ok, (step, reason))
                self.assertIn(step, detail)

    def test_a_permitted_skip_needs_its_reason(self):
        for reason in (None, "", "skipped", "platform win32: POSIX pseudo-terminal and FIFO probes"):
            steps = (("unit", "pass"), ("cargo-test", "pass"), ("acceptance-a2", "pass"), ("lock", "skipped", reason) if reason is not None else ("lock", "skipped"))
            ok, detail = judge("macos-arm64", "quick", [report(steps=steps, host=MAC)], HEAD)
            self.assertFalse(ok, reason)
            self.assertIn("without the reason the gate gives them (lock)", detail)

    def test_a_platform_skip_counts_on_its_platform_only(self):
        win = {"system": "Windows", "machine": "AMD64"}
        why = "platform win32: the campaign has not yet run on a Windows host (its process-tree stop there is new, D-2215)"
        inv = ["unit", "soundness", "cargo-test", "acceptance-a2"]
        steps = (("unit", "pass"), ("soundness", "skipped", why), ("cargo-test", "pass"), ("acceptance-a2", "pass"))
        self.assertTrue(rec.judge_host("windows-x86_64", "quick", [report(steps=steps, host=win)], HEAD, inv)[0])
        ok, detail = rec.judge_host("macos-arm64", "quick", [report(steps=steps, host=MAC)], HEAD, inv)
        self.assertFalse(ok)
        self.assertIn("must run (soundness)", detail)
        ok, detail = rec.judge_host("linux-arm64", "quick", [report(steps=steps, host={"system": "Linux", "machine": "aarch64"})], HEAD, inv)
        self.assertFalse(ok)

    def test_the_permitted_skips_are_the_gates(self):
        import gate
        self.assertEqual(rec.permitted_skips("linux-x86_64", "full"), {})
        self.assertEqual(set(rec.permitted_skips("linux-arm64", "quick")), set(gate.QUICK_SKIPS) | {"postgres"})
        mac = rec.permitted_skips("macos-arm64", "quick")
        self.assertEqual(set(mac), set(gate.QUICK_SKIPS) | set(gate.NON_LINUX_SKIPS) | {"postgres"})
        self.assertEqual(mac["lock"], "quick tier: " + gate.QUICK_SKIPS["lock"])
        self.assertEqual(mac["build"], "platform darwin: " + gate.NON_LINUX_SKIPS["build"])
        self.assertEqual(set(rec.permitted_skips("windows-x86_64", "quick")), set(gate.QUICK_SKIPS) | set(gate.NON_LINUX_SKIPS) | set(gate.WINDOWS_SKIPS) | {"postgres"})
        self.assertEqual(rec.permitted_skips("nowhere", "full"), {})

    def test_the_postgres_step_may_be_skipped_off_linux_x86_64_only(self):
        # X-1407, P-D17: a host without a PostgreSQL server skips the step loudly; the Linux x86-64 release gate may not
        import gate
        import postgres_server
        why = postgres_server.SKIP
        self.assertEqual(rec.permitted_skips("macos-arm64", "quick")["postgres"], why)
        inv = ["unit", "postgres", "cargo-test", "acceptance-a2"]
        steps = (("unit", "pass"), ("postgres", "skipped", why), ("cargo-test", "pass"), ("acceptance-a2", "pass"))
        self.assertTrue(rec.judge_host("macos-arm64", "quick", [report(steps=steps, host=MAC)], HEAD, inv)[0])
        ok, detail = rec.judge_host("linux-x86_64", "full", [report(tier="full", thorough=True, steps=steps)], HEAD, inv)
        self.assertFalse(ok)
        self.assertIn("the postgres step was skipped", detail)
        # and the gate gives the step that reason when it has no server
        res = gate.run_step(rec.ROOT, "postgres", "false", 1) if gate.server_skip("postgres", {}) else None
        if res is not None:
            self.assertEqual((res["status"], res["tail"][0]), ("skipped", why))

    def test_the_reason_is_the_one_the_gate_writes(self):
        import gate
        res = gate.run_step(rec.ROOT, "lock", "true", 1) if gate.platform_skip("lock") else None
        if res is not None:
            self.assertEqual(res["tail"][0], rec.permitted_skips({"darwin": "macos-arm64", "win32": "windows-x86_64"}[gate.sys.platform], "full")["lock"])


class Reviews(unittest.TestCase):
    DEFECTS = [
        {"id": "D-1", "status": "open", "kind": "loud-refusal", "severity": "low"},
        {"id": "D-2", "status": "open", "kind": "soundness", "severity": "high"},
        {"id": "D-3", "status": "open", "kind": "performance", "severity": "high"},
        {"id": "D-4", "status": "fixed", "kind": "soundness", "severity": "critical"},
        {"id": "D-5", "status": "closed", "severity": "high"},
        {"id": "D-6", "status": "open", "kind": "false rejection", "severity": "medium"},
    ]

    def test_dw10_names_correctness_kinds_whatever_the_severity(self):
        reviews = {"D-1": {"decision": "accepted"}, "D-2": {"decision": "release-blocking", "release_blocking": True}}
        named, unreviewed, blocking = rec.dw10(self.DEFECTS, reviews)
        self.assertEqual([d["id"] for d in named], ["D-1", "D-2", "D-6"])
        self.assertEqual((unreviewed, blocking), (["D-6"], ["D-2"]))

    def test_dw10_a_fixed_decision_does_not_fit_an_open_defect(self):
        self.assertEqual(rec.dw10(self.DEFECTS[:1], {"D-1": {"decision": "fixed"}})[1], ["D-1"])

    def test_safety_decision_fits_status(self):
        reviews = {"D-2": {"decision": "release-blocking", "release_blocking": True}, "D-3": {"decision": "fixed"}, "D-5": {"decision": "closed"}}
        unreviewed, blocking = rec.safety(self.DEFECTS, reviews)
        self.assertEqual((unreviewed, blocking), (["D-3"], ["D-2"]))

    def test_closed_defect_never_blocks(self):
        self.assertEqual(rec.safety(self.DEFECTS, {"D-5": {"decision": "closed", "release_blocking": True}})[1], [])

    def test_the_decision_is_read_not_the_flag(self):
        # X-1330: a release-blocking decision blocks whatever the `release_blocking` flag says
        self.assertEqual(rec.safety(self.DEFECTS, {"D-2": {"decision": "release-blocking", "release_blocking": False}})[1], ["D-2"])
        self.assertEqual(rec.safety(self.DEFECTS, {"D-2": {"decision": "accepted", "release_blocking": True}})[1], [])

    def test_an_open_security_defect_is_in_dw10s_scope(self):
        # X-1331: D-1793 and D-1785 were never judged
        defects = [{"id": "D-7", "status": "open", "kind": "security", "severity": "medium"}, {"id": "D-8", "status": "fixed", "kind": "security", "severity": "low"}]
        named, unreviewed, blocking = rec.dw10(defects, {})
        self.assertEqual(([d["id"] for d in named], unreviewed), (["D-7"], ["D-7"]))
        self.assertEqual(rec.dw10(defects, {"D-7": {"decision": "release-blocking"}})[2], ["D-7"])


class DW02(unittest.TestCase):
    FIXTURES = {"PRG-a": "conformance/programs/a.ft", "PKG-b": "conformance/packages/b"}

    def resolve(self, name):
        return {"abc1234": HEAD, HEAD: HEAD, "bbb": "b" * 40}.get(name)

    def results(self):
        rows = [{"id": fid, "path": path, "backend": be, "status": "PASS", "commit": "abc1234", "sha256": "d-" + path, "expected": "accept", "observed": "accept"}
                for fid, path in self.FIXTURES.items() for be in rec.BACKENDS]
        return {"commit": "abc1234", "results": rows}

    DEFECTS = [{"id": "D-9", "status": "open", "kind": "loud-refusal", "severity": "low", "results": {"fixtures": ["PKG-b"], "backends": ["native"]}}]
    REVIEWS = {"D-9": {"decision": "accepted"}}

    def judge(self, res, fixtures=None, defects=None, reviews=None):
        return rec.dw02(res, HEAD, fixtures or self.FIXTURES, digest=lambda p: "d-" + p, resolve=self.resolve,
                        defects=self.DEFECTS if defects is None else defects, reviews=self.REVIEWS if reviews is None else reviews)

    def test_complete_results_hold(self):
        self.assertEqual(self.judge(self.results()), (True, []))

    def test_every_gap_is_refused(self):
        # X-1330: each variant of missing evidence (claude 3, grok 3, codex 5)
        def drop(res, fid=None, be=None):
            res["results"] = [r for r in res["results"] if not ((fid is None or r["id"] == fid) and (be is None or r["backend"] == be))]
        variants = {
            "no results": lambda r: drop(r),
            "results missing": lambda r: drop(r, "PKG-b"),
            "interpreter missing": lambda r: drop(r, "PRG-a", "interpreter"),
            "subset run": lambda r: r.update(subset={"rules": [], "fixtures": ["PRG-a"]}),
            "results commit empty": lambda r: r.update(commit=""),
            "results commit absent": lambda r: r.pop("commit"),
            "results at another commit": lambda r: r.update(commit="bbb"),
            "a result's commit empty": lambda r: r["results"][0].update(commit=""),
            "a result's commit a one-letter prefix": lambda r: r["results"][0].update(commit="a"),
            "no observation": lambda r: r["results"][1].pop("observed"),
            "no expectation": lambda r: r["results"][1].update(expected=None),
            "stale fixture": lambda r: r["results"][2].update(sha256="0" * 64),
            "a fixture that does not exist": lambda r: r["results"][2].update(path=None),
            "a failure": lambda r: r["results"][3].update(status="FAIL"),
            "a known defect": lambda r: r["results"][3].update(status="KNOWN"),
        }
        for name, change in variants.items():
            res = self.results()
            change(res)
            ok, problems = self.judge(res)
            self.assertFalse(ok, name)
            self.assertTrue(problems, name)

    def native(self, res, fid="PKG-b"):
        return next(r for r in res["results"] if r["id"] == fid and r["backend"] == "native")

    def test_an_accepted_refusal_holds(self):
        res = self.results()
        self.native(res).update(status="ACCEPTED", observed="build-error:E0308", defect="D-9")
        self.assertEqual(self.judge(res), (True, []))

    def test_what_the_verifier_refuses_does_not_hold(self):
        # grok 5 (v1.0 round 2): the record's DW-02 holds only what the plan's verifier would (X-1340)
        def accepted(r, **change):
            self.native(r).update(dict(dict(status="ACCEPTED", observed="build-error:E0308", defect="D-9"), **change))
        variants = {
            "a path that is not the fixture's": lambda r: r["results"][0].update(path="docs/delivery/README.md", sha256="d-docs/delivery/README.md"),
            "a result for no linked fixture": lambda r: r["results"].append(dict(r["results"][0], id="PRG-z")),
            "a result on no release backend": lambda r: r["results"].append(dict(r["results"][0], backend="wasm")),
            "a result given twice": lambda r: r["results"].append(dict(r["results"][0])),
            "a PASS observing another output": lambda r: r["results"][1].update(observed="wrong-output"),
            "an accepted wrong output": lambda r: accepted(r, observed="wrong-output"),
            "an accepted refusal on the VM": lambda r: r["results"][4].update(status="ACCEPTED", observed="build-error:E0308", defect="D-9"),
            "an accepted refusal with no defect": lambda r: accepted(r, defect=None),
            "an accepted refusal naming another defect": lambda r: accepted(r, defect="D-8"),
            "an accepted refusal the VM fails": lambda r: (accepted(r), next(x for x in r["results"] if x["id"] == "PKG-b" and x["backend"] == "vm").update(status="FAIL")),
            "an accepted refusal the interpreter fails": lambda r: (accepted(r), next(x for x in r["results"] if x["id"] == "PKG-b" and x["backend"] == "interpreter").update(status="FAIL")),
            "an accepted refusal of another fixture": lambda r: (accepted(r), self.native(r, "PRG-a").update(status="ACCEPTED", observed="build-error:E0308", defect="D-9")),
        }
        for name, change in variants.items():
            res = self.results()
            change(res)
            ok, problems = self.judge(res)
            self.assertFalse(ok, name)
            self.assertTrue(problems, name)
        for name, defects, reviews in (("a review that blocks", None, {"D-9": {"decision": "release-blocking"}}), ("no review", None, {}),
                                       ("a fixed defect", [dict(self.DEFECTS[0], status="fixed")], None),
                                       ("a defect naming the VM", [dict(self.DEFECTS[0], results={"fixtures": ["PKG-b"], "backends": ["vm"]})], None)):
            res = self.results()
            accepted(res)
            self.assertFalse(self.judge(res, defects=defects, reviews=reviews)[0], name)

    def test_counts_and_detail(self):
        rows = [{"backend": "native", "status": s} for s in ("PASS", "PASS", "ACCEPTED", "KNOWN", "FAIL")] + [{"backend": "vm", "status": "PASS"}]
        by = rec.dw02_counts(rows)
        self.assertEqual(by["native"], {"PASS": 2, "KNOWN": 1, "ACCEPTED": 1, "other": 1})
        detail = rec.dw02_detail("abc1234", HEAD, by)
        self.assertIn("native: 2 pass, 1 known defect, 1 accepted refusal, 1 fail", detail)
        self.assertIn("vm: 1 pass, 0 known defect, 0 accepted refusal, 0 fail", detail)


class Editions(unittest.TestCase):
    def test_migrate_is_exercised(self):
        # claude 10: criterion 10 runs migrate on a package that states no edition, on each toolchain
        d = rec.migration_probe("migrate-unit-test")
        manifest = os.path.join(rec.ROOT, d, "project.yaml")
        with open(manifest, encoding="utf-8") as fh:
            self.assertNotIn("edition", fh.read())
        self.assertTrue(os.path.exists(os.path.join(rec.ROOT, d, "tests", "main_test.ft")))
        calls = []

        def good(args):
            calls.append(args[-2:])
            if args[-1] == "--check":
                return (0, "", "") if len(calls) == 3 else (1, "project.yaml: edition: 1\n", "")
            with open(manifest, "a", encoding="utf-8", newline="") as fh:
                fh.write("edition: 1\n")
            return 0, "migrated to edition 1\n", ""
        facts, problems = rec.migrate_facts("fortisc", ["fortisc"], probe=d, runner=good)
        self.assertEqual((len(facts), problems), (3, []))
        for broken in ("check exits 0", "migrate fails", "nothing written", "check after it exits 1"):
            d = rec.migration_probe("migrate-unit-test")
            state = {"n": 0}

            def bad(args):
                state["n"] += 1
                n = state["n"]
                if n == 1:
                    return (0, "", "") if broken == "check exits 0" else (1, "project.yaml: edition: 1\n", "")
                if n == 2:
                    if broken == "migrate fails":
                        return 1, "", "not migrated, nothing written"
                    if broken != "nothing written":
                        with open(manifest, "a", encoding="utf-8", newline="") as fh:
                            fh.write("edition: 1\n")
                    return 0, "", ""
                return (1, "", "") if broken == "check after it exits 1" else (0, "", "")
            self.assertTrue(rec.migrate_facts("fortisc", ["fortisc"], probe=d, runner=bad)[1], broken)

    def test_steps_of_a_rejected_report_do_not_count(self):
        # grok 4: the full tier's steps count only from a report DW-08 accepts
        from unittest.mock import patch
        steps = {"migration": "pass", "unit": "pass", "cargo-test": "pass"}
        with patch.object(rec, "run", lambda *a, **k: (0, "", "")), patch.object(rec, "migrate_facts", lambda name, cmd: ([f"{name} migrated"], [])):
            ok, detail = rec.editions("Fortis 1.0 fixes edition 1.", steps, (False, "linux-x86_64 (full): a report at 000000000000"))
        self.assertFalse(ok)
        self.assertIn("DW-08 does not accept", detail)

    def test_codes_in_reads_error_records_only(self):
        text = '{"code": "E-NAM-001", "severity": "error"}\n{"code": "W-LNT-001", "severity": "warning"}\nnot json {\n{"code": "E-TYP-040"}\n'
        self.assertEqual(rec.codes_in(text), ["E-NAM-001", "E-TYP-040"])

    def test_probe_package_states_its_edition(self):
        d = rec.edition_probe(99)
        with open(os.path.join(rec.ROOT, d, "project.yaml"), encoding="utf-8") as fh:
            manifest = fh.read()
        self.assertIn("\nedition: 99\n", manifest)
        self.assertTrue(manifest.startswith("schema: fortis.project/v1\n"))
        self.assertTrue(os.path.exists(os.path.join(rec.ROOT, d, "src", "main.ft")))


if __name__ == "__main__":
    unittest.main()
