"""D-901, D-2198, X-1349: the release workflow's shards cover the tier, fit 40 minutes by their measured durations on
GitHub's runners (30 until 1.1.0-rc.2, whose steps took 1.7 times the owner's pool's time there), with the jobs' limits
above them, and every job the release needs is required; X-1350 and X-1351: what a run may take from an earlier one."""
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import textwrap
import unittest
import unittest.mock

from support import ROOT

# the planned end of the last shard, in seconds: 40 minutes less the job's own set-up (35 s at rc.2), on an average
# runner. The interpreter's whole run, which several shards repeat, and the wait for the build job's toolchain are most of
# the longest: a slow runner passes 40 minutes, so the jobs' limit is 75, which a shard 1.2 times slower still ends within
PLANNED = 2360
SETUP = 40
LIMIT = 75


class ReleasePlan(unittest.TestCase):
    def setUp(self):
        self.text = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        sections = re.split(r"^  ([\w-]+):\n", self.text.split("\njobs:\n", 1)[1], flags=re.M)
        self.jobs = dict(zip(sections[1::2], sections[2::2]))

    def number(self, name):
        return int(re.search(rf"^  {name}: (\d+)$", self.text, re.M).group(1))

    def test_matrices_cover_every_planned_shard(self):
        shards = re.search(r"shard: \[([\d, ]+)\]", self.jobs["checks"]).group(1)
        self.assertEqual([int(n) for n in shards.split(",")], list(range(1, self.number("SHARDS") + 1)))
        parts = re.search(r"part: \[unit, ([\d, ]+)\]", self.jobs["public-tree"]).group(1)
        self.assertEqual([int(n) for n in parts.split(",")], list(range(1, self.number("PUBLIC_SHARDS") + 1)))
        self.assertIn("build: [release, debug]\n        part: [1, 2]\n", self.jobs["rust-tests"])

    def ends(self, tier, shards, build=0, thorough=False):
        argv = ["--tier", tier, "--plan-shards", str(shards)] + (["--build-seconds", str(build)] if build else []) + (["--thorough"] if thorough else [])
        out = subprocess.run([sys.executable, "-I", "conformance/tools/gate.py"] + argv, cwd=ROOT, capture_output=True, text=True, encoding="utf-8").stdout
        times = [int(t) for t in re.findall(r"^shard \d+/\d+ \(about (\d+) s", out, re.M)]
        self.assertEqual(len(times), shards, out)
        return times, out

    def test_every_shard_is_planned_to_end_within_forty_minutes(self):
        build = self.number("BUILD_SECONDS")
        times, out = self.ends("full", self.number("SHARDS"), build, True)
        self.assertLess(max(times), PLANNED, out)
        self.assertIn('--build-seconds "$BUILD_SECONDS"', self.jobs["checks"])
        times, out = self.ends("quick", self.number("PUBLIC_SHARDS"), build)
        self.assertLess(max(times), PLANNED, out)
        self.assertEqual(self.jobs["public-tree"].count('--build-seconds "$BUILD_SECONDS"'), 1)

    def test_a_slower_runner_still_ends_within_the_jobs_limits(self):
        # rc.2: checks (3) and (7) were cancelled at the 60-minute limit, and public-tree (7) passed its gate's 50 minutes
        sys.path.insert(0, str(ROOT / "conformance" / "tools"))
        import gate
        build = self.number("BUILD_SECONDS")
        for job, tier, shards, thorough in (("checks", "full", self.number("SHARDS"), True), ("public-tree", "quick", self.number("PUBLIC_SHARDS"), False)):
            with self.subTest(job=job), unittest.mock.patch.object(gate, "THOROUGH_ON", thorough):
                limit = int(re.search(r"^    timeout-minutes: (\d+)$", self.jobs[job], re.M).group(1))
                self.assertEqual(limit, LIMIT)
                timings = gate.load_timings(tier)
                for shard in gate.plan_shards(tier, shards, 0, build):
                    self.assertLess(gate.shard_seconds(tier, shard, timings, build * 1.2, 1.2) + SETUP, limit * 60, shard)
        # the public gate's own deadline stops it inside its job, which then still uploads its report
        deadline = int(re.search(r"public_tree\.py --check .* --deadline (\d+) ", self.jobs["public-tree"]).group(1))
        self.assertLess(deadline, LIMIT)
        self.assertGreater(deadline * 60, PLANNED * 1.2 + SETUP)

    def test_the_build_jobs_deliver_the_html_checks_harness(self):
        # D-2269: a shard without it compiles the whole compiler again
        ci = (ROOT / ".github/workflows/ci.yml").read_text(encoding="utf-8")
        for text, built in ((self.jobs["build"], "release"), (ci, "ci")):
            with self.subTest(built=built):
                self.assertRegex(text, r"cargo build --(release|profile ci) --manifest-path compiler/Cargo.toml -p fortisc --example html_evidence\n")
                self.assertIn(f"cp compiler/target/{built}/examples/html_evidence dist/compiler/target/release/examples/\n", text)

    def test_every_job_is_required(self):
        needs = re.search(r"^    needs: \[(.*)\]$", self.jobs["full"], re.M).group(1).split(", ")
        # coverage publishes a report and judges nothing; publish and github-release follow full
        self.assertEqual(set(needs), set(self.jobs) - {"full", "coverage", "publish", "github-release"})
        for job in needs:
            if job not in ("guard", "end-to-end"):
                self.assertIn(f"needs.{job}.result", self.jobs["full"], job)

    def test_only_third_party_crates_are_kept_between_runs(self):
        # X-1350: every job that saves a target directory leaves third-party crates alone in it first, and no job keeps
        # the native backend's programs or runtimes
        for job, body in self.jobs.items():
            if "actions/cache@" in body:
                self.assertIn("third_party_cache.py\n          python3 -I .github/scripts/cache_mtimes.py save", body, job)
                self.assertIn("cache_mtimes.py restore", body, job)
                self.assertIn("key: third-party-", body, job)
                self.assertNotIn("restore-keys", body, job)
        self.assertEqual({j for j, b in self.jobs.items() if "actions/cache@" in b}, {"build", "build-faults", "rust-tests"})
        self.assertNotIn("build/native", self.text)

    def guard(self, **values):
        """Run the guard's script in bash with stand-ins for git and gh: (exit status, the `gate` output, what it printed)."""
        step = self.jobs["guard"].split("        run: |\n", 1)[1]
        env = dict(GUARDED="false", CANDIDATE="false", TAG="v1.0.0-rc.2", RUNS="", TAGS="", NEWEST="")
        env.update(values)
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as directory:
            stubs = Path(directory)
            # gh: the runs at the commit, of the event the request names, as `EVENT BRANCH` lines
            (stubs / "gh").write_text('''#!/bin/bash
url="$3"
while read -r event branch; do
  [ -n "$event" ] || continue
  if [[ "$url" == *event=workflow_dispatch* && "$event" != workflow_dispatch ]]; then continue; fi
  if [[ "$url" != *event=* && "$branch" != "$WANTED" ]]; then continue; fi
  echo "https://example.invalid/$event/$branch"
done <<< "$RUNS"
''', encoding="utf-8", newline="")
            (stubs / "git").write_text('''#!/bin/bash
case "$*" in
  "tag --list") echo "$NEWEST" ;;
  "tag --points-at"*) echo "$TAGS" ;;
  rev-parse*) echo tree ;;
esac
''', encoding="utf-8", newline="")
            for name in ("gh", "git"):
                (stubs / name).chmod(0o755)
            output = stubs / "output"
            output.write_text("", encoding="utf-8", newline="")
            r = subprocess.run(["bash", "-c", textwrap.dedent(step)], capture_output=True, text=True, timeout=30, encoding="utf-8",
                               # the step's own variables alone, never those of the job the suite runs in (D-2278)
                               env=dict(PATH=f"{stubs}{os.pathsep}{os.environ['PATH']}", GITHUB_OUTPUT=str(output),
                                        GITHUB_SHA="abc", GITHUB_REPOSITORY="o/r", **(dict(WANTED="v1.0.0-rc.2") | env)))
            got = re.findall(r"^gate=(\w+)$", output.read_text(encoding="utf-8"), re.M)
        return r.returncode, got, r.stdout + r.stderr

    @unittest.skipUnless(os.name == "posix", "runs the workflow's bash step with stand-in commands")
    def test_a_candidate_takes_a_passing_run_by_hand_at_its_commit(self):
        # X-1351
        self.assertEqual(self.guard()[:2], (0, ["run"]))                                        # a run by hand
        self.assertEqual(self.guard(CANDIDATE="true")[:2], (0, ["run"]))                        # no run at the commit
        self.assertEqual(self.guard(CANDIDATE="true", RUNS="push v1.0.0-rc.1")[:2], (0, ["run"]))     # only another tag's
        self.assertEqual(self.guard(CANDIDATE="true", RUNS="workflow_dispatch master")[:2], (0, ["held"]))
        # a release's tag still needs its newest candidate's own passing run: a run by hand is none
        release = dict(GUARDED="true", TAG="v1.0.0", TAGS="v1.0.0-rc.2", NEWEST="v1.0.0-rc.1\nv1.0.0-rc.2")
        self.assertEqual(self.guard(RUNS="push v1.0.0-rc.2", **release)[:2], (0, ["skip"]))
        for runs in ("", "workflow_dispatch master"):
            code, got, _ = self.guard(RUNS=runs, **release)
            self.assertEqual((code, got), (1, []))

    @unittest.skipUnless(os.name == "posix", "runs the workflow's bash step with stand-in commands")
    def test_a_release_is_never_published_from_its_first_candidate(self):
        # X-1353: the first candidate runs on the owner's machines alone
        code, got, said = self.guard(GUARDED="true", TAG="v1.0.1", TAGS="v1.0.1-rc.1", NEWEST="v1.0.1-rc.1", RUNS="push v1.0.1-rc.1", WANTED="v1.0.1-rc.1")
        self.assertEqual((code, got), (1, []))
        self.assertIn("ran on the owner's machines alone", said)

    def test_the_owners_machines_take_the_first_candidate_and_rehearsals_alone(self):
        # X-1353: which runner, by one expression; the public repository's is always GitHub's
        runner = re.search(r"^      runner: \$\{\{ (.*) \}\}$", self.jobs["guard"], re.M).group(1)
        self.assertEqual(runner, "github.repository == 'pickeringtech/fortis-internal' && (inputs.runners == 'own' || (github.event_name == 'push' && "
                                 "github.ref_type == 'tag' && endsWith(github.ref_name, '-rc.1'))) && 'fortis-linux-x64' || 'ubuntu-24.04'")
        # a candidate never takes a rehearsal's run: its title says where it ran
        self.assertIn("run-name: ${{ inputs.runners == 'own' && 'Release, on own machines' || 'Release' }}\n", self.text)
        self.assertIn('(.display_title | contains("own machines") | not)', self.jobs["guard"])
        for job, body in self.jobs.items():
            if "runs-on:" in body:
                # the build has a runner of its own there, so that it never waits behind the jobs that wait for it
                own = ("needs.guard.outputs.runner == 'fortis-linux-x64' && 'fortis-linux-x64-build' || 'ubuntu-24.04'" if job == "build"
                       else "needs.guard.outputs.runner")
                chosen = f"runs-on: ${{{{ {own} }}}}" in body
                # the jobs of a few seconds, and those that publish, stay on GitHub's
                self.assertEqual(chosen, job not in ("guard", "end-to-end", "tier1-evidence", "full", "github-release"), job)
            # the owner's containers have no sudo, and need none
            for step in body.split("\n      - ")[1:]:
                if "sudo " in step:
                    self.assertIn("needs.guard.outputs.runner == 'ubuntu-24.04'", step, job)

    def test_a_held_candidate_still_needs_the_tier1_evidence(self):
        full, evidence = self.jobs["full"], self.jobs["tier1-evidence"]
        self.assertIn("needs.guard.outputs.gate == 'held'", evidence)
        self.assertRegex(full, r'if \[ "\$GATE" = held \]; then\n(?:.*\n)\s+\[ "\$TIER1_RESULT" = success \]\n\s+exit\n')
        for job in ("unit", "build", "build-faults", "rust-tests", "checks", "gitleaks", "public-tree"):
            self.assertIn("if: needs.guard.outputs.gate == 'run'", self.jobs[job])


if __name__ == "__main__":
    unittest.main()
