"""The website's install.sh (X-1368) against a stand-in for curl, with small archives that install/archive.py packs: what it
installs, what it refuses, and what it leaves alone. install/check_installer.py runs it over HTTPS in containers, at a release."""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

from support import ROOT

INSTALLER = ROOT / "website" / "src" / "install.sh"
spec = importlib.util.spec_from_file_location("fortis_archive", ROOT / "install" / "archive.py")
archive = importlib.util.module_from_spec(spec)
spec.loader.exec_module(archive)

# curl as install.sh calls it: the address's last part is a file of $RELEASE, or the download fails as curl does on a 404
CURL = '''#!/bin/sh
echo "$*" >> "$RELEASE/asked"
while [ $# -gt 1 ]; do
  if [ "$1" = --output ]; then out=$2; fi
  shift
done
case $1 in
  https://github.com/pickeringtech/fortis/releases/*) ;;
  *) exit 1 ;;
esac
if [ ! -f "$RELEASE/${1##*/}" ]; then
  echo "curl: (22) The requested URL returned error: 404" >&2
  exit 22
fi
cat "$RELEASE/${1##*/}" > "$out"
'''
UNAME = '#!/bin/sh\nif [ "$1" = -s ]; then echo "${SYSTEM:-Linux}"; else echo "${MACHINE:-x86_64}"; fi\n'


@unittest.skipUnless(os.name == "posix", "the installer is for Linux and macOS")
class Installer(unittest.TestCase):
    VERSION, HOST = "1.0.2", "linux-x86_64"

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.release, self.home, tools = self.tmp / "release", self.tmp / "home", self.tmp / "tools"
        for folder in (self.release, self.home, tools):
            folder.mkdir()
        for name, text in (("curl", CURL), ("uname", UNAME)):
            (tools / name).write_bytes(text.encode())
            (tools / name).chmod(0o755)
        # a shell that is not bash, fish or zsh, which writes no completions: bash as sh would set SHELL to the login shell
        self.env = {"HOME": str(self.home), "PATH": f"{tools}{os.pathsep}{os.environ['PATH']}", "RELEASE": str(self.release), "SHELL": "/bin/sh"}
        self.publish(self.VERSION)

    def publish(self, version, host=HOST):
        """A release of a Fortis whose commands only say which they are."""
        name = f"fortis-{version}-{host}.tar.gz"
        command = (f"#!/bin/sh\necho fortis {version}\n".encode(), 0o755)
        archive.pack(str(self.release / name), name[:-7], {"bin/fortis": command, "bin/fortisc": command,
                                                           "lib/fortis/release.json": ((json.dumps({"version": version, "host": host}, sort_keys=True) + "\n").encode(), 0o644)}, 0)
        self.archive = self.release / name
        self.list(f"{hashlib.sha256(self.archive.read_bytes()).hexdigest()}  {name}\n")

    def list(self, text):
        (self.release / "SHA256SUMS").write_bytes(f"{'1' * 64}  fortis-{self.VERSION}-elsewhere.tar.gz\n{text}".encode())

    def install(self, script=None, **settings):
        r = subprocess.run(["sh"], input=INSTALLER.read_bytes() if script is None else script, env=dict(self.env, **settings), cwd=self.tmp, capture_output=True, timeout=60)
        return r.returncode, r.stdout.decode(), r.stderr.decode()

    def asked(self):
        path = self.release / "asked"
        return path.read_text(encoding="utf-8").splitlines() if path.exists() else []

    def refused(self, says, **settings):
        """The installer stops, says why, and leaves the home folder as it was."""
        before = sorted(p.relative_to(self.home).as_posix() for p in self.home.rglob("*"))
        code, _, err = self.install(**settings)
        self.assertEqual(code, 1, err)
        self.assertIn(says, err)
        self.assertEqual(sorted(p.relative_to(self.home).as_posix() for p in self.home.rglob("*")), before)

    def test_it_installs_the_newest_release(self):
        code, out, err = self.install()
        self.assertEqual((code, err), (0, ""), out)
        self.assertEqual(sorted(os.listdir(self.home)), [".fortis"])
        self.assertEqual(sorted(os.listdir(self.home / ".fortis")), [self.VERSION, "bin"])
        self.assertEqual({n: os.readlink(self.home / ".fortis/bin" / n) for n in os.listdir(self.home / ".fortis/bin")},
                         {n: f"../{self.VERSION}/bin/{n}" for n in ("fortis", "fortisc")})
        self.assertIn('    export PATH="$HOME/.fortis/bin:$PATH"\n', out)
        self.assertIn("To remove Fortis: rm -rf ~/.fortis\n", out)
        base = "https://github.com/pickeringtech/fortis/releases"
        self.assertEqual([line.split()[-1] for line in self.asked()], [f"{base}/latest/download/SHA256SUMS", f"{base}/download/v{self.VERSION}/{self.archive.name}"])
        for line in self.asked():
            self.assertIn("--proto =https ", line)

    def test_a_second_version_takes_the_commands_and_the_first_stays(self):
        self.install()
        self.publish("1.0.10")
        code, out, err = self.install(FORTIS_VERSION="v1.0.10", PATH=f"{self.env['PATH']}{os.pathsep}{self.home}/.fortis/bin")
        self.assertEqual((code, err), (0, ""))
        self.assertNotIn("export PATH", out)
        self.assertEqual(sorted(os.listdir(self.home / ".fortis")), ["1.0.10", self.VERSION, "bin"])
        self.assertEqual(os.readlink(self.home / ".fortis/bin/fortis"), "../1.0.10/bin/fortis")
        # back to the first, which is there: only its list is asked for
        self.publish(self.VERSION)
        asked = len(self.asked())
        code, out, _ = self.install(FORTIS_VERSION=self.VERSION)
        self.assertEqual((code, len(self.asked()) - asked), (0, 1))
        self.assertIn("already", out)
        self.assertEqual(os.readlink(self.home / ".fortis/bin/fortis"), f"../{self.VERSION}/bin/fortis")

    def test_a_bad_release_installs_nothing(self):
        good = self.archive.read_bytes()
        for what, data in (("cut short", good[:len(good) // 2]), ("changed", good[:-1] + bytes([good[-1] ^ 1])), ("empty", b"")):
            with self.subTest(what):
                self.archive.write_bytes(data)
                self.refused("is not the file that the release lists")
        self.archive.unlink()
        self.refused("could not download")
        for what, text, says in (("no download for this host", "", "the release has no download for linux-x86_64"),
                                 ("a sum cut short", f"{'a' * 63}  {self.archive.name}\n", "damaged"),
                                 ("a sum that is none", f"{'g' * 64}  {self.archive.name}\n", "damaged"),
                                 ("a version that is a path", f"{'a' * 64}  fortis-../../x-{self.HOST}.tar.gz\n", "a version that is none"),
                                 ("two downloads", f"{'a' * 64}  {self.archive.name}\n" * 2, "two downloads")):
            with self.subTest(what):
                self.list(text)
                self.refused(says)
        (self.release / "SHA256SUMS").unlink()
        self.refused("could not download")

    def test_the_list_of_another_release_is_refused(self):
        self.refused("the list of release 1.0.3 names 1.0.2", FORTIS_VERSION="1.0.3")

    def test_what_it_did_not_install_is_left_alone(self):
        commands = self.home / ".fortis" / "bin"
        commands.mkdir(parents=True)
        for what, make in (("a file", lambda p: p.write_bytes(b"mine")), ("a link elsewhere", lambda p: p.symlink_to("/opt/fortis/bin/fortis")),
                           ("a folder", lambda p: p.mkdir()), ("a link to a version that is none", lambda p: p.symlink_to("../../x/bin/fortis"))):
            with self.subTest(what):
                make(commands / "fortis")
                self.refused("this script did not make it")
                self.assertEqual(self.asked(), [])
                (commands / "fortis").rmdir() if (commands / "fortis").is_dir() and not (commands / "fortis").is_symlink() else (commands / "fortis").unlink()
        (self.home / ".fortis" / self.VERSION).mkdir()
        self.refused("it is not Fortis 1.0.2")
        commands.rmdir()
        commands.symlink_to(self.home)
        self.refused("is a link to another folder")

    def test_several_at_once(self):
        # each run waits at the last moment before it puts the version in its place, until every run is there
        tools, runs, names = self.tmp / "tools", 4, [self.VERSION, "bin"]
        (tools / "mv").write_bytes(f'''#!/bin/sh
for to; do :; done
if [ "${{to##*/}}" = {self.VERSION} ]; then
  mkdir -p "$RELEASE/here/$$"
  n=0
  while [ "$(ls "$RELEASE/here" | wc -l)" -lt {runs} ] && [ $n -lt 100 ]; do sleep 0.1; n=$((n + 1)); done
fi
exec {shutil.which("mv")} "$@"
'''.encode())
        (tools / "mv").chmod(0o755)
        for _ in range(5):
            shutil.rmtree(self.release / "here", ignore_errors=True)
            shutil.rmtree(self.home / ".fortis", ignore_errors=True)
            started = [subprocess.Popen(["sh"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=self.env, cwd=self.tmp) for _ in range(runs)]
            for p in started:
                p.stdin.write(INSTALLER.read_bytes())
                p.stdin.close()
            for p in started:
                said = p.stdout.read().decode()
                p.stdout.close()
                self.assertEqual(p.wait(60), 0, said)
            self.assertEqual(sorted(os.listdir(self.home / ".fortis")), names)
            self.assertEqual(sorted(os.listdir(self.home / ".fortis" / self.VERSION)), ["bin", "lib"])
            self.assertEqual(os.readlink(self.home / ".fortis/bin/fortis"), f"../{self.VERSION}/bin/fortis")

    def test_what_a_killed_run_left_is_ignored(self):
        left = self.home / ".fortis" / ".install.Ab12Cd"
        left.mkdir(parents=True)
        (left / "SHA256SUMS").write_bytes(b"part")
        self.assertEqual(self.install()[0], 0)
        self.assertEqual(sorted(os.listdir(self.home / ".fortis")), [".install.Ab12Cd", self.VERSION, "bin"])

    def test_a_folder_that_others_can_change_is_refused(self):
        self.install()
        fortis = self.home / ".fortis"
        for folder in (fortis, fortis / "bin", fortis / self.VERSION):
            for mode in (0o777, 0o757):
                with self.subTest(folder.name, mode=oct(mode)):
                    folder.chmod(mode)
                    self.refused("belongs to someone else, or others can write to it")
                    folder.chmod(0o755)
        self.assertEqual(self.install()[0], 0)
        # this user by another number: what is there belongs to someone else
        other = self.tmp / "tools" / "id"
        other.write_bytes(b"#!/bin/sh\necho 54321\n")
        other.chmod(0o755)
        if os.geteuid():
            self.refused("belongs to someone else")

    def test_the_settings(self):
        for settings, says in (({"FORTIS_VERSION": "latest"}, "FORTIS_VERSION is a release's number"), ({"FORTIS_VERSION": "1.0"}, "FORTIS_VERSION is a release's number"),
                               ({"FORTIS_VERSION": "../1.0.2"}, "FORTIS_VERSION is a release's number"), ({"FORTIS_HOME": "here"}, "starts with /"),
                               ({"FORTIS_HOME": "/a:b"}, "cannot hold a colon"),
                               *(({"FORTIS_HOME": f"/a{c}b"}, "cannot hold a colon") for c in '"$`\\\n')):
            with self.subTest(settings):
                self.refused(says, **settings)
        self.assertEqual(self.asked(), [])
        place = self.home / "an other"
        code, out, err = self.install(FORTIS_HOME=f"{place}/")
        self.assertEqual((code, err, sorted(os.listdir(place))), (0, "", [self.VERSION, "bin"]))
        self.assertIn(f'    export PATH="{place}/bin:$PATH"\n', out)
        # a folder that may hold more than Fortis is never the thing to remove
        self.assertIn(f'To remove Fortis: rm -rf "{place}/{self.VERSION}" "{place}/bin/fortis" "{place}/bin/fortisc"\n', out)
        self.assertIn(f'    fish_add_path "{self.home}/.fortis/bin"\n', self.install(SHELL="/usr/bin/fish")[1])

    def test_completions_go_where_the_shell_finds_them(self):
        bash = self.home / ".local/share/bash-completion/completions/fortis"
        fish = self.home / ".config/fish/completions/fortis.fish"
        code, out, err = self.install(SHELL="/bin/bash")
        self.assertEqual((code, err), (0, ""))
        self.assertEqual(bash.read_text(encoding="utf-8"), "# Fortis's install.sh wrote this file: the completions of the fortis on your PATH\n"
                                                           'eval "$(fortis completions bash 2>/dev/null)"\n')
        self.assertIn("To remove Fortis: rm -rf ~/.fortis ~/.local/share/bash-completion/completions/fortis\n", out)
        # again: the file is the script's own, and stays
        code, out, _ = self.install(SHELL="/bin/bash")
        self.assertEqual(code, 0)
        self.assertNotIn("is there already", out)
        self.assertIn("completions/fortis\n", out)
        code, out, _ = self.install(SHELL="/usr/bin/fish")
        self.assertEqual(fish.read_text(encoding="utf-8").splitlines()[1], "fortis completions fish 2>/dev/null | source")
        self.assertIn("To remove Fortis: rm -rf ~/.fortis ~/.config/fish/completions/fortis.fish\n", out)
        # the shells' own settings for where they look
        code, _, _ = self.install(SHELL="/bin/bash", XDG_DATA_HOME=str(self.home / "data"))
        self.assertTrue((self.home / "data/bash-completion/completions/fortis").is_file())
        self.install(SHELL="/bin/bash", BASH_COMPLETION_USER_DIR=str(self.home / "mine"))
        self.assertTrue((self.home / "mine/completions/fortis").is_file())
        # a path that needs quoting is quoted, so that the line that removes it removes it
        odd = self.home / "it's $data"
        code, out, _ = self.install(SHELL="/bin/bash", XDG_DATA_HOME=str(odd))
        removal = out.split("To remove Fortis: ", 1)[1].splitlines()[0]
        self.assertTrue(removal.endswith("'\\''s $data/bash-completion/completions/fortis'"), removal)
        subprocess.run(["sh", "-c", removal.replace("rm -rf ~/.fortis ", "rm ")], env=self.env, check=True, timeout=60)
        self.assertFalse((odd / "bash-completion/completions/fortis").exists())
        # zsh, and a shell it does not know: a line to add, and no file
        before = sorted(p.relative_to(self.home).as_posix() for p in self.home.rglob("*") if ".fortis" not in p.parts)
        code, out, _ = self.install(SHELL="/bin/zsh")
        self.assertIn('    eval "$(fortis completions zsh)"\n', out)
        self.assertIn("after compinit", out)
        self.install(SHELL="/bin/tcsh")
        self.assertEqual(sorted(p.relative_to(self.home).as_posix() for p in self.home.rglob("*") if ".fortis" not in p.parts), before)

    def test_a_completion_file_it_did_not_write_is_left_alone(self):
        bash = self.home / ".local/share/bash-completion/completions/fortis"
        bash.parent.mkdir(parents=True)
        for make in (lambda: bash.write_bytes(b"mine\n"), lambda: bash.symlink_to(self.home / "elsewhere")):
            make()
            code, out, err = self.install(SHELL="/bin/bash")
            self.assertEqual((code, err), (0, ""))
            self.assertIn("~/.local/share/bash-completion/completions/fortis is there already, and this script did not write it", out)
            self.assertIn("To remove Fortis: rm -rf ~/.fortis\n", out)
            self.assertEqual(bash.read_bytes() if not bash.is_symlink() else os.readlink(bash), b"mine\n" if not bash.is_symlink() else str(self.home / "elsewhere"))
            bash.unlink()

    @unittest.skipUnless(shutil.which("bash"), "bash")
    def test_the_bash_file_completes_with_the_fortis_on_path(self):
        self.install(SHELL="/bin/bash")
        tools = self.tmp / "tools"
        # bin/fortis under this test's own Python, which is new enough on every host, as the launcher would choose one
        (tools / "fortis").write_bytes(f'#!/bin/sh\nexec "{sys.executable}" -I "{ROOT / "bin" / "fortis"}" "$@"\n'.encode())
        (tools / "fortis").chmod(0o755)
        r = subprocess.run(["bash", "--norc", "--noprofile", "-c", '. "$1"; complete -p fortis', "bash", str(self.home / ".local/share/bash-completion/completions/fortis")],
                           env=dict(self.env, PATH=f"{tools}{os.pathsep}{os.environ['PATH']}"), capture_output=True, encoding="utf-8", timeout=60)
        self.assertEqual((r.stdout, r.stderr), ("complete -o default -F _fortis fortis\n", ""))

    def test_a_host_without_a_download_is_told_the_other_way(self):
        for system, machine in (("Linux", "riscv64"), ("FreeBSD", "amd64"), ("MINGW64_NT-10.0", "x86_64"), ("Darwin", "x86_64")):
            with self.subTest(system=system, machine=machine):
                self.refused("build Fortis from its source instead", SYSTEM=system, MACHINE=machine)
        self.publish(self.VERSION, "linux-arm64")
        self.assertEqual(self.install(SYSTEM="Linux", MACHINE="aarch64")[0], 0)

    def test_a_script_that_was_cut_short_does_nothing(self):
        script = INSTALLER.read_bytes()
        self.assertTrue(script.endswith(b"\n}\n\nmain\n"))
        ends = [i for i, c in enumerate(script) if c == 10]
        # at every tenth line's end and in the middle of the line after it, and in the last line
        cuts = {e + n for e in ends[::10] for n in (0, 1, 9)} | {len(script) - n for n in (2, 3, 4, 5, 6, 7, 8)}
        for cut in sorted(c for c in cuts if c < len(script) - 1):
            self.install(script[:cut])
            self.assertEqual((os.listdir(self.home), self.asked()), ([], []), f"cut at {cut}: {script[:cut][-60:]}")


if __name__ == "__main__":
    unittest.main()
