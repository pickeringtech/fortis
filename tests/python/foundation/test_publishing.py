"""What is published by hand for a release (X-1368): the rights and the order of the workflows that do it, and the downloads' scripts
with a stand-in for `gh`: all or nothing, nothing replaced, and GitHub's storage asked again (D-2297). The container images' script
is in documentation/test_container_images.py."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import tempfile
import unittest
from unittest import mock

from support import ROOT

WORKFLOWS = ROOT / ".github" / "workflows"
if not WORKFLOWS.is_dir():
    raise unittest.SkipTest("the workflows are not in this checkout")


def script(path):
    spec = importlib.util.spec_from_file_location(Path(path).stem, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


fetch, attach = script(".github/scripts/fetch_artifacts.py"), script(".github/scripts/attach_downloads.py")


def quietly(call, *args):
    """(what `call` returned or exited with, what it printed)."""
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        try:
            code = call(*args)
        except SystemExit as e:
            code = e.code
    return code, out.getvalue()


class Workflows(unittest.TestCase):
    def test_every_action_is_pinned_to_a_commit(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for line in re.findall(r"^\s*(?:- )?uses: (.*)$", path.read_text(encoding="utf-8"), re.M):
                with self.subTest(path.name, uses=line):
                    self.assertRegex(line, r"^(\./\.github/workflows/[\w-]+\.yml|[\w./-]+@[0-9a-f]{40} # \S.*)$")

    def test_only_the_last_job_can_write_and_it_builds_nothing(self):
        for name, first, last, writes in (("downloads.yml", "build", "attach", {"contents"}), ("images.yml", "check", "publish", {"packages"})):
            with self.subTest(name):
                text = (WORKFLOWS / name).read_text(encoding="utf-8")
                head, body = text.split("\njobs:\n", 1)
                self.assertEqual(re.findall(r"^  (\w+):", head.split("\non:\n", 1)[1].split("\npermissions:", 1)[0], re.M), ["workflow_dispatch"])
                self.assertIn("\npermissions:\n  contents: read\n", head)
                sections = re.split(r"^  ([\w-]+):\n", body, flags=re.M)
                jobs = dict(zip(sections[1::2], sections[2::2]))
                self.assertEqual(list(jobs), [first, last])
                self.assertIn(f"    needs: [{first}]\n", jobs[last])
                for job, steps in jobs.items():
                    self.assertIn("    if: github.repository == 'pickeringtech/fortis'\n", steps)
                    rights = dict(re.findall(r"^      ([\w-]+): (read|write)\b", steps.split("    permissions:\n", 1)[1].split("    env:\n", 1)[0], re.M))
                    self.assertEqual({r for r, kind in rights.items() if kind == "write"}, writes if job == last else set())
                    self.assertEqual(steps.count("actions/checkout@"), steps.count("persist-credentials: false"))
                    # an input reaches a script through the environment alone, never as a part of its text
                    for run in re.findall(r"^        run: (.*(?:\n {10}.*)*)", steps, re.M):
                        self.assertNotIn("${{", run)
                self.assertNotRegex(jobs[last], r"archive\.py|check\.py|cargo")
                # the storage is asked again by the script, which the action does not do
                self.assertIn("fetch_artifacts.py", jobs[last])
                self.assertNotRegex(text, r"download-artifact@|--clobber")

    def test_every_download_and_image_has_its_own_runner(self):
        text = (WORKFLOWS / "downloads.yml").read_text(encoding="utf-8")
        hosts = dict(re.findall(r"- \{host: ([\w-]+), runner: ([\w.-]+)\}", text))
        self.assertEqual(hosts, {"linux-x86_64": "ubuntu-24.04", "linux-arm64": "ubuntu-24.04-arm", "macos-arm64": "macos-15"})
        self.assertEqual(sorted(hosts), list(attach.HOSTS))
        self.assertEqual(sorted(re.findall(r"download-(linux-\w+|macos-\w+)\b", text.split("\n  attach:\n", 1)[1])), list(attach.HOSTS))
        text = (WORKFLOWS / "images.yml").read_text(encoding="utf-8")
        self.assertEqual(re.findall(r"- \{architecture: (\w+), runner: ([\w.-]+)\}", text), [("amd64", "ubuntu-24.04"), ("arm64", "ubuntu-24.04-arm")])


class Fetch(unittest.TestCase):
    def fetch(self, refusals, *args):
        calls = []
        with tempfile.TemporaryDirectory() as tmp:
            def gh(argv, timeout):
                calls.append(argv)
                dest = argv[argv.index("--dir") + 1]
                self.assertFalse(os.path.exists(dest))
                os.makedirs(dest)
                Path(dest, "part" if len(calls) <= refusals else "file").write_bytes(b"x")
                return (1, "HTTP 503: Egress is over the account limit") if len(calls) <= refusals else (0, "")
            with mock.patch.object(fetch, "gh", gh), mock.patch.object(fetch.time, "sleep") as sleep, mock.patch.dict(os.environ, GITHUB_REPOSITORY="o/r", GITHUB_RUN_ID="7"):
                code, out = quietly(fetch.main, ["--into", tmp, *args])
            got = sorted(p.relative_to(tmp).as_posix() for p in Path(tmp).rglob("*") if p.is_file())
        return code, got, [c.args[0] for c in sleep.call_args_list], out, calls

    def test_a_refusal_is_asked_again(self):
        code, got, waits, _, calls = self.fetch(2, "a", "b")
        self.assertEqual((code, got, waits), (0, ["a/file", "b/file"], [60, 120]))
        self.assertEqual(calls[0][:5], ["run", "download", "7", "--repo", "o/r"])

    def test_it_gives_up(self):
        code, _, waits, out, _ = self.fetch(99, "a", "b")
        self.assertEqual((code, waits), (1, [60, 120, 180, 240]))
        self.assertIn("a did not arrive (attempt 5)", out)
        self.assertEqual(self.fetch(99, "a", "--deadline", "100")[2], [60])


class GitHub:
    """A release's page, as `gh` shows it: `refuse` maps (what, name) to how the next calls end, the last one for ever when it is
    followed by Ellipsis. What is uploaded while it is refused is stored whole ("stored"), in part ("part") or not at all ("502");
    "taken" is someone else who attaches a file of that name just before."""

    def __init__(self, test, assets=(), refuse=(), draft=False):
        self.test, self.refusals, self.draft, self.number, self.now = test, {k: list(v) for k, v in dict(refuse).items()}, draft, 0, 0.0
        self.assets, self.calls = {}, []
        for name in assets:
            self.store(name, b"theirs", "someone")
        self.theirs = dict(self.assets)

    def store(self, name, data, who=attach.USER, state="uploaded"):
        self.number += 1
        self.assets[name] = {"id": self.number, "name": name, "state": state, "size": len(data), "digest": f"sha256:{hashlib.sha256(data).hexdigest()}", "uploader": {"login": who}, "data": data}

    def refusal(self, what, name):
        left = self.refusals.get((what, name)) or self.refusals.get((what, "*")) or []
        if not left:
            return None
        return left[0] if left[1:] == [...] else left.pop(0)

    def gh(self, *args, timeout):
        self.test.assertGreater(timeout, 0)
        self.calls.append(args)
        self.now += 5
        if args[:2] == ("release", "upload"):
            self.test.assertEqual(args[4:], ("--repo", "o/r"))
            name, data = os.path.basename(args[3]), Path(args[3]).read_bytes()
            if name in self.assets:
                return 1, "", f"asset under the same name already exists: [{name}]"
            how = self.refusal("upload", name)
            if how == "taken":
                self.store(name, b"theirs", "someone")
                self.theirs[name] = self.assets[name]
                return 1, "", f"asset under the same name already exists: [{name}]"
            if how == "slow":
                self.now += timeout
                return 124, "", "gh release upload passed its deadline"
            if how in (None, "stored"):
                self.store(name, data)
            if how == "part":
                self.store(name, data[:3], state="starter")
            return (1, "", "HTTP 502") if how else (0, "", "")
        if args[:3] == ("api", "--method", "DELETE"):
            name = next((n for n, a in self.assets.items() if args[3] == f"repos/o/r/releases/assets/{a['id']}"), None)
            if name is None:
                return 1, "", "gh: Not Found (HTTP 404)"
            self.test.assertNotIn(name, self.theirs)
            if self.refusal("delete", name):
                return 1, "", "HTTP 502"
            del self.assets[name]
            return 0, "", ""
        self.test.assertEqual(args, ("api", "repos/o/r/releases/tags/v1.0.2"))
        if self.refusal("read", "release"):
            return 1, "", "HTTP 502"
        return 0, json.dumps({"draft": self.draft, "assets": [{k: v for k, v in a.items() if k != "data"} for a in self.assets.values()]}), ""

    def sleep(self, seconds):
        self.now += seconds


class Attach(unittest.TestCase):
    FILES = [f"fortis-1.0.2-{host}.tar.gz" for host in attach.HOSTS]
    ALL = [*FILES, "SHA256SUMS"]

    def attach(self, files=FILES, tag="v1.0.2", **page):
        """Run the script: its status, the files the release then holds, its last line and the page."""
        hub = GitHub(self, **page)
        with tempfile.TemporaryDirectory() as tmp:
            for f in files:
                Path(tmp, f).write_bytes(f.encode())
            with mock.patch.object(attach, "gh", hub.gh), mock.patch.object(attach.time, "sleep", hub.sleep), mock.patch.object(attach.time, "monotonic", lambda: hub.now), \
                    mock.patch.dict(os.environ, GITHUB_REPOSITORY="o/r"):
                code, out = quietly(attach.main, [tag, *(os.path.join(tmp, f) for f in files)])
        self.assertLessEqual(hub.now, attach.UPLOADS + attach.CLEAN_UP + 30)      # 5 s for a call that the stand-in lets pass its deadline
        # whatever happened, what someone else attached is there as it was
        self.assertEqual({n: hub.assets.get(n) for n in hub.theirs}, hub.theirs)
        return code, list(hub.assets), out.strip().splitlines()[-1], hub

    def test_the_archives_then_their_list(self):
        for refuse in ({}, {("upload", self.FILES[1]): ["502", "502"]}, {("upload", self.FILES[1]): ["part"]}, {("read", "release"): ["502", "502"]}):
            with self.subTest(refuse):
                code, there, _, hub = self.attach(refuse=refuse)
                self.assertEqual((code, there), (0, self.ALL))
                self.assertEqual(hub.assets["SHA256SUMS"]["data"].decode(), "".join(f"{hashlib.sha256(f.encode()).hexdigest()}  {f}\n" for f in self.FILES))

    def test_a_file_that_is_stored_although_its_upload_failed_counts(self):
        for name in self.ALL:
            code, there, _, hub = self.attach(refuse={("upload", name): ["stored"]})
            self.assertEqual((code, there, sum(c[:2] == ("release", "upload") for c in hub.calls)), (0, self.ALL, 4))

    def test_all_or_nothing(self):
        for name in self.ALL:
            for how in ("502", "part", "slow"):
                with self.subTest(name, how=how):
                    code, there, last, _ = self.attach(assets=["notes.pdf"], refuse={("upload", name): [how, ...], ("delete", "*"): ["502", "502"]})
                    self.assertEqual((code, there), (1, ["notes.pdf"]))
                    self.assertIn("v1.0.2 has no download, as GitHub lists it", last)
        for files in (self.FILES[:2], self.FILES[:2] + ["fortis-1.0.3-macos-arm64.tar.gz"], self.FILES + ["other"]):
            with self.subTest(files):
                self.assertEqual(self.attach(files=files)[:2], (1, []))

    def test_when_the_deletes_fail_too_it_says_what_is_left(self):
        code, there, last, _ = self.attach(refuse={("upload", self.FILES[2]): ["502", ...], ("delete", "*"): ["502", ...]})
        self.assertEqual((code, there), (1, self.FILES[:2]))
        self.assertIn(f"HALF PUBLISHED. It holds {', '.join(self.FILES[:2])}. Take off what this run could not: {', '.join(self.FILES[:2])} ", last)
        # the list goes first, so a release that keeps an archive has no download for install.sh
        code, there, last, _ = self.attach(refuse={("upload", "SHA256SUMS"): ["part", ...], ("delete", self.FILES[0]): ["502", ...]})
        self.assertEqual((code, there), (1, self.FILES[:1]))
        # and when GitHub answers nothing more, it does not say that the release is empty
        hub_goes = {("upload", self.FILES[2]): ["502", ...], ("read", "release"): [None, "502", ...]}
        code, there, last, _ = self.attach(refuse=hub_goes)
        self.assertEqual((code, there), (1, self.FILES[:2]))
        self.assertIn("GitHub DOES NOT SAY WHAT v1.0.2 HOLDS NOW", last)

    def test_a_name_that_someone_takes_meanwhile_stays_theirs(self):
        for k, name in enumerate(self.ALL):
            with self.subTest(name):
                code, there, last, _ = self.attach(refuse={("upload", name): ["taken"]})
                self.assertEqual((code, there), (1, [name]))
                self.assertIn(f"HALF PUBLISHED. It holds {name}. Not this run's, and left alone: {name}", last)
                code, there, last, _ = self.attach(refuse={("upload", name): ["502", "taken"], ("delete", "*"): ["502", ...]})
                self.assertEqual((code, sorted(there)), (1, sorted(self.ALL[:k + 1])))

    def test_nothing_that_exists_is_replaced(self):
        for name in self.ALL:
            code, there, last, _ = self.attach(assets=[name])
            self.assertEqual((code, there), (1, [name]))
            self.assertIn("a download never changes", last)

    def test_only_a_release(self):
        self.assertEqual(self.attach(files=[])[:2], (0, []))
        self.assertEqual(self.attach(files=[], draft=True)[0], 1)
        self.assertEqual(self.attach(refuse={("read", "release"): ["502", ...]})[:2], (1, []))
        for tag in ("1.0.2", "v1.0.2-rc.1", "v1.0", "v1.0.2\n"):
            self.assertEqual(self.attach(tag=tag)[:2], (1, []), tag)

    def test_the_job_outlasts_its_scripts(self):
        job = (WORKFLOWS / "downloads.yml").read_text(encoding="utf-8").split("\n  attach:\n", 1)[1]
        self.assertNotIn("--deadline", job)
        fetched = int(re.search(r'"--deadline", type=int, default=(\d+)', (ROOT / ".github/scripts/fetch_artifacts.py").read_text(encoding="utf-8")).group(1))
        self.assertGreaterEqual(60 * int(re.search(r"timeout-minutes: (\d+)", job).group(1)), fetched + attach.UPLOADS + attach.CLEAN_UP + 600)


if __name__ == "__main__":
    unittest.main()
