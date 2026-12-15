"""`fortis upgrade` (X-1373) on a stand-in for an install that install.sh made, against releases that a local server gives as
GitHub gives them (the newest's list through a redirection), never the network: what it installs, that it asks for what
install.sh asks for, and that every failure leaves the install as it was. The server speaks plain HTTP, so these tests allow
that scheme in place of HTTPS; that the command refuses anything else is tested on its own."""
import contextlib
import hashlib
import http.server
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import ssl
import subprocess
import tempfile
import threading
import unittest
import urllib.request
from unittest.mock import patch

from support import ROOT
import installation
import upgrade

spec = importlib.util.spec_from_file_location("fortis_archive", ROOT / "install" / "archive.py")
archive = importlib.util.module_from_spec(spec)
spec.loader.exec_module(archive)

HOST = "linux-x86_64"
PROJECT = "/pickeringtech/fortis"


class Releases(http.server.ThreadingHTTPServer):
    """Each release's files, at /pickeringtech/fortis/releases/download/vVERSION/NAME, and the newest's list through a
    redirection from /pickeringtech/fortis/releases/latest/download/SHA256SUMS, as GitHub serves them."""

    def __init__(self, folder):
        self.folder, self.latest, self.asked, self.elsewhere = folder, None, [], None
        super().__init__(("127.0.0.1", 0), Answer)


class Answer(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        server = self.server
        server.asked.append(self.path)
        latest = f"{PROJECT}/releases/latest/download/"
        if self.path.startswith(latest):
            to = server.elsewhere or f"{PROJECT}/releases/download/v{server.latest}/{self.path[len(latest):]}"
            self.send_response(302)
            self.send_header("Location", to)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        prefix = f"{PROJECT}/releases/download/"
        path = server.folder / self.path[len(prefix):] if self.path.startswith(prefix) and ".." not in self.path else None
        if path is None or not path.is_file():
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        data = path.read_bytes()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, *args):
        pass


def executable(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="")
    path.chmod(0o755)


@unittest.skipUnless(os.name == "posix", "an install of install.sh is for Linux and macOS")
class Upgrade(unittest.TestCase):
    OLD, NEW = "1.0.2", "1.0.3"

    def setUp(self):
        self.tmp = Path(os.path.realpath(tempfile.mkdtemp()))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.home, self.releases = self.tmp / "home", self.tmp / "releases"
        self.fortis = self.home / ".fortis"
        top = self.fortis / self.OLD
        for name in installation.COMMANDS:
            executable(top / "bin" / name, f"#!/bin/sh\necho {name} {self.OLD}\n")
        executable(top / "lib/fortis/compiler/target/release/fortisc", f"#!/bin/sh\necho fortisc {self.OLD}\n")
        (top / "lib/fortis/release.json").write_text(json.dumps({"host": HOST, "version": self.OLD}, sort_keys=True) + "\n", encoding="utf-8", newline="")
        self.root = top / "lib" / "fortis"
        (self.fortis / "bin").mkdir()
        for name in installation.COMMANDS:
            (self.fortis / "bin" / name).symlink_to(f"../{self.OLD}/bin/{name}")
        self.server = Releases(self.releases)
        threading.Thread(target=self.server.serve_forever, kwargs={"poll_interval": 0.05}, daemon=True).start()
        self.addCleanup(self.server.server_close)
        self.addCleanup(self.server.shutdown)
        self.publish(self.OLD)
        self.publish(self.NEW)

    def publish(self, version, members=None, latest=True):
        """A release whose commands only say which they are, packed as install/archive.py packs one, and its list."""
        folder = self.releases / f"v{version}"
        folder.mkdir(parents=True, exist_ok=True)
        name = f"fortis-{version}-{HOST}.tar.gz"
        command = (f"#!/bin/sh\necho fortis {version}\n".encode(), 0o755)
        files = {"bin/fortis": command, "bin/fortisc": command,
                 "lib/fortis/compiler/target/release/fortisc": (f"#!/bin/sh\necho fortisc {version}\n".encode(), 0o755),
                 "lib/fortis/release.json": ((json.dumps({"host": HOST, "version": version}, sort_keys=True) + "\n").encode(), 0o644)}
        archive.pack(str(folder / name), name[:-7], dict(files, **(members or {})), 0)
        self.archive = folder / name
        self.list(f"{hashlib.sha256(self.archive.read_bytes()).hexdigest()}  {name}\n", version)
        if latest:
            self.server.latest = version

    def list(self, text, version=None):
        folder = self.releases / f"v{version or self.NEW}"
        (folder / "SHA256SUMS").write_bytes(f"{'1' * 64}  fortis-{version or self.NEW}-elsewhere.tar.gz\n{text}".encode())

    def upgrade(self, *argv, root=None):
        out, err = io.StringIO(), io.StringIO()
        with patch.object(upgrade, "REPOSITORY", f"http://127.0.0.1:{self.server.server_port}{PROJECT}"), patch.object(upgrade, "SCHEMES", ("http",)), \
                patch.dict(os.environ, {"HOME": str(self.home)}), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = upgrade.main(list(argv), str(root or self.root))
        return code, out.getvalue(), err.getvalue()

    def state(self):
        """Everything in the home folder: each file's bytes and each link's target."""
        return {p.relative_to(self.home).as_posix(): (os.readlink(p) if p.is_symlink() else p.read_bytes() if p.is_file() else None)
                for p in sorted(self.home.rglob("*"))}

    def refused(self, says, *argv, **options):
        before, asked = self.state(), len(self.server.asked)
        code, out, err = self.upgrade(*argv, **options)
        self.assertEqual(code, 1, (out, err))
        self.assertIn(says, err)
        self.assertEqual(self.state(), before)
        return self.server.asked[asked:]

    def links(self):
        return {name: os.readlink(self.fortis / "bin" / name) for name in installation.COMMANDS}

    def test_it_installs_the_newest_beside_this_one(self):
        code, out, err = self.upgrade()
        self.assertEqual((code, err), (0, ""), out)
        self.assertEqual(sorted(os.listdir(self.fortis)), [self.OLD, self.NEW, "bin"])
        self.assertEqual(self.links(), {n: f"../{self.NEW}/bin/{n}" for n in installation.COMMANDS})
        self.assertEqual(sorted(os.listdir(self.fortis / self.NEW)), ["bin", "lib"])
        self.assertEqual((self.fortis / self.NEW / "bin/fortis").stat().st_mode & 0o777, 0o755)
        # the addresses that install.sh asks for, the newest's list through its redirection
        self.assertEqual(self.server.asked, [f"{PROJECT}/releases/latest/download/SHA256SUMS", f"{PROJECT}/releases/download/v{self.NEW}/SHA256SUMS",
                                             f"{PROJECT}/releases/download/v{self.NEW}/{self.archive.name}"])
        self.assertIn(f"Fortis {self.NEW} is installed in {self.fortis / self.NEW}", out)
        self.assertIn(f"    ln -sfn ../{self.OLD}/bin/fortis ~/.fortis/bin/fortis && ln -sfn ../{self.OLD}/bin/fortisc ~/.fortis/bin/fortisc\n", out)
        # the newest now: nothing more to do
        code, out, _ = self.upgrade(root=self.fortis / self.NEW / "lib" / "fortis")
        self.assertEqual((code, out), (0, f"Fortis {self.NEW} is the newest release\n"))

    def test_the_way_back_that_it_prints_goes_back(self):
        _, out, _ = self.upgrade()
        line = out.splitlines()[-1].strip().replace("~", str(self.home))
        self.assertEqual(subprocess.run(["sh", "-c", line], timeout=60).returncode, 0)
        self.assertEqual(self.links(), {n: f"../{self.OLD}/bin/{n}" for n in installation.COMMANDS})

    def test_check_says_whether_there_is_a_newer_one(self):
        before = self.state()
        code, out, err = self.upgrade("--check")
        self.assertEqual((code, out, err), (0, f"Fortis {self.NEW} is out, and this is {self.OLD}: fortis upgrade installs it\n", ""))
        self.assertEqual(self.state(), before)
        self.assertEqual([p.rsplit("/", 1)[-1] for p in self.server.asked], ["SHA256SUMS", "SHA256SUMS"])
        self.server.latest = self.OLD
        self.assertEqual(self.upgrade("--check")[:2], (0, f"Fortis {self.OLD} is the newest release\n"))

    def test_a_version_that_is_there_already_is_used_again(self):
        self.upgrade()
        for name in installation.COMMANDS:
            (self.fortis / "bin" / name).unlink()
            (self.fortis / "bin" / name).symlink_to(f"../{self.OLD}/bin/{name}")
        asked = len(self.server.asked)
        code, out, _ = self.upgrade()
        self.assertEqual(code, 0)
        self.assertIn("already", out)
        self.assertEqual([p.rsplit("/", 1)[-1] for p in self.server.asked[asked:]], ["SHA256SUMS", "SHA256SUMS"])
        self.assertEqual(self.links(), {n: f"../{self.NEW}/bin/{n}" for n in installation.COMMANDS})
        # one that is not that version is not used
        shutil.rmtree(self.fortis / self.NEW)
        (self.fortis / self.NEW).mkdir()
        for name in installation.COMMANDS:
            (self.fortis / "bin" / name).unlink()
            (self.fortis / "bin" / name).symlink_to(f"../{self.OLD}/bin/{name}")
        self.refused(f"it is not Fortis {self.NEW} for {HOST}")

    def test_a_bad_release_changes_nothing(self):
        good = self.archive.read_bytes()
        for what, data in (("cut short", good[:len(good) // 2]), ("changed", good[:-1] + bytes([good[-1] ^ 1])), ("empty", b"")):
            with self.subTest(what):
                self.archive.write_bytes(data)
                self.refused("is not the file that the release lists")
        self.archive.unlink()
        self.refused("could not download")
        for what, text, says in (("no download for this host", "", f"the release has no download for {HOST}"),
                                 ("a sum cut short", f"{'a' * 63}  {self.archive.name}\n", "damaged"),
                                 ("a sum that is none", f"{'g' * 64}  {self.archive.name}\n", "damaged"),
                                 ("a version that is a path", f"{'a' * 64}  fortis-../../x-{HOST}.tar.gz\n", "a version that is none"),
                                 ("two downloads", f"{'a' * 64}  {self.archive.name}\n" * 2, "two downloads")):
            with self.subTest(what):
                self.list(text)
                self.refused(says)
        (self.releases / f"v{self.NEW}" / "SHA256SUMS").unlink()
        self.refused("could not download")

    def test_a_download_that_is_not_what_it_says_changes_nothing(self):
        self.publish(self.NEW, {"lib/fortis/release.json": (b'{"host": "linux-x86_64", "version": "9.9.9"}\n', 0o644)})
        self.refused(f"the download is not Fortis {self.NEW} for {HOST}")
        self.publish(self.NEW, {"lib/fortis/compiler/target/release/fortisc": (b"#!/bin/sh\nexit 1\n", 0o755)})
        self.refused("the download does not run on this computer")
        self.publish(self.NEW, {"../../escaped": (b"x", 0o644)})
        self.refused("could not unpack the download")
        self.assertFalse(any(p.name == "escaped" for p in self.tmp.rglob("*")))

    def test_links_that_cannot_be_switched_are_put_back(self):
        replace = os.replace

        def failing(made, link):
            if str(link).endswith("fortisc"):
                raise PermissionError(13, "Permission denied")
            return replace(made, link)
        with patch.object(upgrade.os, "replace", failing):
            self.refused("could not link")
        self.assertEqual(self.links(), {n: f"../{self.OLD}/bin/{n}" for n in installation.COMMANDS})

    def test_a_redirection_to_another_scheme_is_refused(self):
        self.server.elsewhere = "ftp://127.0.0.1/SHA256SUMS"
        self.assertEqual([p.rsplit("/", 1)[-1] for p in self.refused("which is not HTTPS")], ["SHA256SUMS"])

    def test_what_install_sh_did_not_install_is_refused(self):
        self.refused("is a checkout" if (ROOT / ".git").exists() else "was not installed by install.sh", root=ROOT)
        by_hand = self.tmp / f"fortis-{self.OLD}-{HOST}"
        shutil.copytree(self.fortis / self.OLD, by_hand, symlinks=True)
        self.refused("is a download at", root=by_hand / "lib" / "fortis")
        self.assertEqual(self.server.asked, [])

    def test_an_install_whose_links_name_another_version_is_refused(self):
        (self.fortis / "bin" / "fortisc").unlink()
        (self.fortis / "bin" / "fortisc").symlink_to("../1.0.1/bin/fortisc")
        self.refused("fortisc links to Fortis 1.0.1, not to this Fortis 1.0.2")

    def test_a_folder_that_others_can_change_is_refused(self):
        for folder in (self.fortis, self.fortis / "bin"):
            with self.subTest(folder.name):
                folder.chmod(0o777)
                self.refused("others can write to it")
                folder.chmod(0o755)
        self.assertEqual(self.server.asked, [])

    def test_usage(self):
        with contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(upgrade.main(["--now"], str(self.root)), 2)
        self.assertIn("usage: fortis upgrade [--check]", err.getvalue())


@unittest.skipUnless(os.name == "posix" and shutil.which("openssl"), "openssl, to make a certificate of the test's own")
class OverHttps(Upgrade):
    """The same over TLS, with the schemes that the command allows (HTTPS alone), against a server whose certificate a
    certificate authority of the test's own signed: an upgrade, and a redirection to plain HTTP that is refused."""

    @classmethod
    def setUpClass(cls):
        tls = Path(os.path.realpath(tempfile.mkdtemp()))
        cls.addClassCleanup(shutil.rmtree, tls, True)

        def openssl(*args):
            subprocess.run(["openssl", *args], cwd=tls, check=True, capture_output=True, timeout=60)
        (tls / "names").write_text("subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\nsubjectKeyIdentifier=hash\nauthorityKeyIdentifier=keyid\n", encoding="utf-8", newline="")
        try:
            openssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=fortis upgrade test",
                    "-addext", "keyUsage=critical,keyCertSign")
            openssl("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "server.key", "-out", "server.csr", "-subj", "/CN=localhost")
            openssl("x509", "-req", "-in", "server.csr", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "names", "-out", "server.pem")
        except subprocess.CalledProcessError as error:
            raise unittest.SkipTest(f"this openssl does not make the certificates: {error.stderr[-300:]!r}")
        cls.tls = tls

    def setUp(self):
        super().setUp()
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        context.load_cert_chain(self.tls / "server.pem", self.tls / "server.key")
        self.server.socket = context.wrap_socket(self.server.socket, server_side=True)
        self.authority = str(self.tls / "ca.pem")

    def upgrade(self, *argv, root=None):
        made = upgrade.ssl.create_default_context

        def trusting():
            context = made()
            if self.authority:
                context.load_verify_locations(self.authority)
            return context
        out, err = io.StringIO(), io.StringIO()
        with patch.object(upgrade, "REPOSITORY", f"https://localhost:{self.server.server_port}{PROJECT}"), patch.object(upgrade.ssl, "create_default_context", trusting), \
                patch.dict(os.environ, {"HOME": str(self.home)}), contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = upgrade.main(list(argv), str(root or self.root))
        return code, out.getvalue(), err.getvalue()

    def test_a_redirection_to_another_scheme_is_refused(self):
        self.server.elsewhere = f"http://localhost:{self.server.server_port}{PROJECT}/releases/download/v{self.NEW}/SHA256SUMS"
        self.assertEqual([p.rsplit("/", 1)[-1] for p in self.refused("which is not HTTPS")], ["SHA256SUMS"])

    def test_a_server_that_it_cannot_trust_is_refused(self):
        self.authority = None           # only the system's authorities, which did not sign the server's certificate
        self.refused("certificate verify failed")


class HttpsAlone(unittest.TestCase):
    """With the schemes that the command allows, an address or a redirection that is not HTTPS is refused before it is asked."""

    def test_an_address_that_is_not_https_is_refused(self):
        for url in ("http://127.0.0.1:9/SHA256SUMS", "file:///etc/passwd", "ftp://127.0.0.1/x"):
            with self.subTest(url), self.assertRaisesRegex(upgrade.Refused, "is not HTTPS"):
                upgrade.get(url, os.devnull)

    def test_a_redirection_to_plain_http_is_refused(self):
        request = urllib.request.Request("https://github.com/pickeringtech/fortis/releases/latest/download/SHA256SUMS")
        with self.assertRaisesRegex(upgrade.Refused, "which is not HTTPS"):
            upgrade.Redirections().redirect_request(request, None, 302, "Found", {}, "http://example.invalid/SHA256SUMS")
        self.assertIsNotNone(upgrade.Redirections().redirect_request(request, None, 302, "Found", {}, "https://objects.example.invalid/x"))
        self.assertEqual((upgrade.REPOSITORY, upgrade.SCHEMES), ("https://github.com/pickeringtech/fortis", ("https",)))


class Command(unittest.TestCase):
    def test_fortis_runs_it_and_its_help_names_it(self):
        import runpy
        command = runpy.run_path(str(ROOT / "bin" / "fortis"))
        calls = []
        with patch.object(upgrade, "main", lambda argv, root: calls.append((argv, root)) or 0):
            self.assertEqual(command["command_main"](["upgrade", "--check"]), 0)
        self.assertEqual(calls, [(["--check"], command["ROOT"])])
        self.assertIn("fortis upgrade [--check]", command["__doc__"])


if __name__ == "__main__":
    unittest.main()
