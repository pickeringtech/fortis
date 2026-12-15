"""Platform 4.2 (v1.1.0; X-1366): the files an application serves. tests/cases/http/files_read.json holds what a folder may
hold and how one that cannot be served is named, for interpreter/files.py as for fortis-runtime's `files`. The first row of
tests/cases/http/files.json is a program and its folder, served for real by `fortis run`; every other row sends its
requests on one connection and expects exactly its answers: the status, every header but the date, the request's ID and
`Connection`, the body, and the route its access record names. compiler/crates/fortisc/tests/http_files.rs holds the VM
and native code to the same rows."""
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import unittest

from support import ROOT, read_cases, table_tests
from interpreter import files
import hostcmd   # how a served program is asked to stop on this host (X-1232)

ROWS = read_cases("http/files.json")
SITE, REQUESTS = ROWS[0], ROWS[1:]
MANIFEST = 'schema: fortis.project/v1\nname: site\nversion: 1.0.0\nentry: main\nexports: []\ndependencies:\n  fortis: "1.0"\n'
NOT_COMPARED = ("date", "x-request-id", "connection")


def content(given) -> bytes:
    if isinstance(given, str):
        return given.encode("utf-8")
    return bytes.fromhex(given["hex"]) if "hex" in given else (given["repeat"][0] * given["repeat"][1]).encode("utf-8")


def write_site(directory: str) -> None:
    for path, data in {"project.yaml": MANIFEST, "src/main.ft": SITE["input"]["program"], **{f"public/{p}": c for p, c in SITE["input"]["files"].items()}}.items():
        at = os.path.join(directory, *path.split("/"))
        os.makedirs(os.path.dirname(at), exist_ok=True)
        with open(at, "wb") as f:
            f.write(content(data))


def check_read(test, given, expect):
    only = given.get("only")
    if only == "linux" and sys.platform != "linux" or only == "unix" and os.name != "posix":
        test.skipTest(f"a name or an entry only {only} makes")
    with tempfile.TemporaryDirectory(prefix="fortis-files-") as base:
        for kind, path, *more in given["make"]:
            at = os.path.join(base, *path.split("/"))
            os.makedirs(os.path.dirname(at) if kind != "folder" else at, exist_ok=True)
            if kind in ("file", "raw"):
                at = os.path.join(os.fsencode(at), bytes.fromhex(more[0])) if kind == "raw" else at
                with open(at, "wb") as f:
                    f.write((more[0] if kind == "file" and more else "x").encode("utf-8"))
            elif kind == "sparse":
                with open(at, "wb") as f:
                    f.truncate(int(more[0]))
            elif kind == "link":
                os.symlink(more[0], at)
            elif kind == "pipe":
                os.mkfifo(at)
        try:
            got = {"files": list(files.read(base, given["folder"], given.get("files", files.MAX_FILES), given.get("bytes", files.MAX_BYTES)))}
        except files.Fault as fault:
            got = {"fault": [fault.path, fault.reason]}
        test.assertEqual(got, expect)


def swap(inside: str, outside: str, stop) -> None:
    """Exchange two entries in one step, over and over (Linux's renameat2, RENAME_EXCHANGE)."""
    import ctypes
    rename = ctypes.CDLL(None, use_errno=True).renameat2
    while not stop.is_set():
        for _ in range(100):
            rename(-100, os.fsencode(inside), -100, os.fsencode(outside), 2)


class ReadTests(unittest.TestCase):
    def test_a_link_swapped_in_while_the_folder_is_read_is_never_followed(self):
        """The review of X-1366: a file, and a folder, exchanged with a link to a secret between the look and the open."""
        if sys.platform != "linux":
            self.skipTest("renameat2")
        import multiprocessing
        spawn = multiprocessing.get_context("fork")
        for swapped in ("a.txt", "sub"):
            with self.subTest(swapped=swapped), tempfile.TemporaryDirectory(prefix="fortis-race-") as base:
                for path, text in {"secret.txt": "SECRET", "out/a.txt": "SECRET", "public/a.txt": "plain", "public/sub/a.txt": "plain"}.items():
                    os.makedirs(os.path.dirname(os.path.join(base, path)), exist_ok=True)
                    with open(os.path.join(base, path), "w", encoding="utf-8", newline="") as f:
                        f.write(text)
                os.symlink("../secret.txt" if swapped == "a.txt" else "../out", os.path.join(base, "other"))
                stop = spawn.Event()
                swapper = spawn.Process(target=swap, args=(os.path.join(base, "public", swapped), os.path.join(base, "other"), stop), daemon=True)
                swapper.start()
                read = refused = 0
                try:
                    began = time.monotonic()
                    # long enough to meet the race, and on a slow machine until both outcomes have been seen
                    while (passed := time.monotonic() - began) < 1.5 or passed < 30 and not (read and refused):
                        try:
                            got = files.read(base, "public")
                        except files.Fault as fault:
                            self.assertIn(fault.reason, (files.A_LINK, "it cannot be read"))
                            refused += 1
                            continue
                        self.assertNotIn(b"SECRET", got.values())
                        read += 1
                finally:
                    stop.set()
                    swapper.join(10)
                self.assertTrue(read and refused, (read, refused))

    def test_bounds_are_the_specifications(self):
        self.assertEqual((files.MAX_FILES, files.MAX_BYTES), (10_000, 256 * 1024 * 1024))

    def test_an_unreadable_file_is_named(self):
        if os.name != "posix" or os.geteuid() == 0:
            self.skipTest("permissions do not stop this user")
        with tempfile.TemporaryDirectory() as base:
            os.makedirs(os.path.join(base, "public"))
            with open(os.path.join(base, "public", "a.txt"), "w", encoding="utf-8", newline="") as f:
                os.fchmod(f.fileno(), 0)
            with self.assertRaises(files.Fault) as caught:
                files.read(base, "public")
        self.assertEqual((caught.exception.path, caught.exception.reason), ("public/a.txt", "it cannot be read"))


table_tests(ReadTests, "http/files_read.json", check_read)


def free_port() -> int:
    from http_kit.test_backends import free_port as draw
    return draw()


class Connection:
    """One HTTP/1.1 connection, read byte by byte as the wire has it."""

    def __init__(self, port: int):
        self.sock = socket.create_connection(("127.0.0.1", port), timeout=60)
        self.file = self.sock.makefile("rb")

    def send(self, request: dict, rid: str) -> None:
        body = request.get("body")
        lines = [f"{request['method']} {request['target']} HTTP/1.1", "Host: site.example", f"X-Request-Id: {rid}"]
        lines += [f"{k}: {v}" for k, v in request.get("headers", [])]
        lines += [f"Content-Length: {len(body)}"] if body is not None else []
        self.sock.sendall(("\r\n".join(lines) + "\r\n\r\n" + (body or "")).encode("utf-8"))

    def answer(self, method: str):
        status = int(self.file.readline().split()[1])
        headers = {}
        while (line := self.file.readline().rstrip(b"\r\n")):
            name, _, value = line.decode("ascii").partition(":")
            name = name.lower()
            assert name == "connection" or name not in headers, f"{name} is sent twice"
            headers[name] = value.strip()
        length = 0 if method == "HEAD" or status == 304 else int(headers["content-length"])
        return status, headers, self.file.read(length)

    def close(self):
        self.file.close()
        self.sock.close()


class Served:
    """The site, served by `command` (a list that ends where the site's directory goes, or a whole command)."""

    def __init__(self, command, limited: bool):
        self.port = free_port()
        self.err = tempfile.NamedTemporaryFile(prefix="fortis-files-", suffix=".log", delete=False)
        env = {**os.environ, "APP__PORT": str(self.port), "APP__LIMITED": "true" if limited else "false", "PYTHONUTF8": "1"}
        self.process = subprocess.Popen(command, stdout=subprocess.DEVNULL, stderr=self.err, env=env, **hostcmd.served())
        until = time.monotonic() + 120
        while True:
            try:
                socket.create_connection(("127.0.0.1", self.port), timeout=1).close()
                return
            except OSError:
                if self.process.poll() is not None or time.monotonic() > until:
                    said = self.records_text()
                    self.stop()
                    raise AssertionError(f"the site did not start: {said}") from None
                time.sleep(0.05)

    def records_text(self) -> str:
        with open(self.err.name, encoding="utf-8") as f:
            return f.read()

    def route(self, rid: str) -> str:
        """The route of the request's access record, which the host writes before it answers."""
        until = time.monotonic() + 10
        while time.monotonic() < until:
            for line in self.records_text().splitlines():
                if rid in line and line.startswith("{"):
                    record = json.loads(line)
                    if record.get("request_id", record.get("requestId", record.get("request"))) == rid:
                        return record["route"]
            time.sleep(0.02)
        raise AssertionError(f"no access record names {rid}")

    def stop(self):
        if self.process.poll() is None:
            hostcmd.shutdown(self.process)
            try:
                self.process.wait(60)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait()
        self.err.close()
        if os.path.exists(self.err.name):
            os.unlink(self.err.name)
        return self.process.returncode


def check_row(test, served: Served, row: dict) -> None:
    connection = Connection(served.port)
    try:
        for i, (request, expect) in enumerate(zip(row["input"]["requests"], row["expect"], strict=True)):
            with test.subTest(request=f"{request['method']} {request['target'][:60]} {request.get('headers', '')}"):
                rid = f"{row['name'][:50]}-{i}"
                connection.send(request, rid)
                status, headers, body = connection.answer(request["method"])
                test.assertEqual(status, expect["status"])
                # a head the boundary cannot read has an ID of the host's own
                known = headers.get("x-request-id")
                test.assertTrue(known)
                compared = {k: v for k, v in headers.items() if k not in NOT_COMPARED}
                if "code" in expect:
                    compared.pop("content-length")
                    test.assertEqual(compared, expect["headers"])
                    test.assertEqual(json.loads(body)["code"] if body else "", expect["code"])
                else:
                    test.assertEqual(compared, expect["headers"])
                    sent = b"" if request["method"] == "HEAD" else content(SITE["input"]["files"][expect["file"]]) if "file" in expect else expect["body"].encode()
                    test.assertEqual(len(body), len(sent))
                    test.assertTrue(body == sent)
                test.assertEqual(served.route(known), expect["route"])
        if row["input"].get("close"):
            test.assertEqual(connection.file.read(), b"")
    finally:
        connection.close()


def check_host(test, command) -> None:
    """What no row says: slow clients hold nobody else, no series has a path, and a stop waits for a file."""
    served = Served(command, limited=False)
    try:
        slow = [Connection(served.port) for _ in range(40)]
        for i, c in enumerate(slow):
            c.send({"method": "GET", "target": "/large.bin"}, f"slow-{i}")
        quick = Connection(served.port)
        began = time.monotonic()
        for i in range(20):
            quick.send({"method": "GET", "target": ("/app.css", "/count")[i % 2]}, f"quick-{i}")
            test.assertEqual(quick.answer("GET")[0], 200)
        test.assertLess(time.monotonic() - began, 20)
        quick.send({"method": "GET", "target": "/metrics"}, "metrics")
        text = quick.answer("GET")[2].decode()
        test.assertIn('route="files"', text)
        test.assertNotIn("app.css", text)
        test.assertNotIn("large.bin", text)
        for c in slow[1:]:
            c.close()
        quick.close()
        # a request answered but not yet read when the host is asked to stop is read whole
        import threading
        stopped = []
        stopping = threading.Thread(target=lambda: stopped.append(served.stop()))
        stopping.start()
        time.sleep(0.5)
        status, headers, body = slow[0].answer("GET")
        test.assertEqual((status, len(body)), (200, SITE["expect"]["large.bin"][0]))
        slow[0].close()
        stopping.join(70)
        test.assertEqual(stopped, [0])
    finally:
        served.stop()


class ServedTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory(prefix="fortis-site-")
        write_site(cls.directory.name)
        cls.command = [sys.executable, "-I", str(ROOT / "bin" / "fortis"), "run", "--format", "json", cls.directory.name]
        cls.addClassCleanup(cls.directory.cleanup)
        cls.plain = Served(cls.command, False)
        cls.addClassCleanup(cls.plain.stop)
        cls.limited = Served(cls.command, True)
        cls.addClassCleanup(cls.limited.stop)

    @classmethod
    def tearDownClass(cls):
        codes = [cls.plain.stop(), cls.limited.stop()]
        assert codes == [0, 0], codes

    def test_the_folder_is_read_whole(self):
        import hashlib
        got = files.read(self.directory.name, "public")
        self.assertEqual({p: [len(c), hashlib.sha256(c).hexdigest()] for p, c in got.items()}, SITE["expect"])

    def test_the_folder_changes_nothing_once_it_is_read(self):
        at = os.path.join(self.directory.name, "public", "late.txt")
        with open(at, "w", encoding="utf-8", newline="") as f:
            f.write("late")
        try:
            c = Connection(self.plain.port)
            c.send({"method": "GET", "target": "/late.txt"}, "late")
            self.assertEqual(c.answer("GET")[0], 404)
            c.close()
        finally:
            os.unlink(at)

    def test_slow_clients_metrics_and_a_graceful_stop(self):
        check_host(self, self.command)


for _row in REQUESTS:
    def _run(self, row=_row):
        check_row(self, self.limited if row["input"].get("limited") else self.plain, row)
    setattr(ServedTests, "test_" + _row["name"], _run)


ADMIN = ('import fortis.http.server { PublicApi, get }\n\nexport class Desk {\n  export n: Int\n\n  @get("/desk")\n  export PublicApi func desk(self) Int => self.n\n}\n\n'
         'export application Admin {\n  state: Desk\n  routes: [Desk.desk]\n  files: "public"\n}\n')
TWO = ("import fortis.host { Console, Network }\nimport two.admin { Admin, Desk }\nimport two.shop { Shop, Shelf }\n\n"
       "try func main(network: Network, console: Console) {\n"
       '  let shop = Shop.start(network, state: Shelf(n: 1)) or fail\n  let admin = Admin.start(network, state: Desk(n: 2)) or fail\n'
       '  let a = shop.client().get("/shelf") or fail\n  let b = shop.client().get("/a.txt") or fail\n'
       '  let c = admin.client().get("/desk") or fail\n  let d = admin.client().get("/a.txt") or fail\n'
       '  console.print("${a.status} ${b.status} ${c.status} ${d.status}")\n}\n')


class TwoApplicationsTests(unittest.TestCase):
    def test_an_application_serves_its_own_folder_alone(self):
        """One application's files are never another's, in one program, on every backend (D-2401; fortisc's
        tests/http_files.rs runs this program on the VM and natively)."""
        with tempfile.TemporaryDirectory(prefix="fortis-two-") as directory:
            shop = ADMIN.replace("Desk", "Shelf").replace("desk", "shelf").replace("Admin", "Shop").replace('  files: "public"\n', "")
            for path, text in {"project.yaml": MANIFEST.replace("name: site", "name: two"), "src/admin.ft": ADMIN, "src/shop.ft": shop, "src/main.ft": TWO, "public/a.txt": "a"}.items():
                at = os.path.join(directory, *path.split("/"))
                os.makedirs(os.path.dirname(at), exist_ok=True)
                with open(at, "w", encoding="utf-8", newline="") as f:
                    f.write(text)
            done = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "run", directory], capture_output=True, encoding="utf-8", timeout=120)
        self.assertEqual((done.returncode, done.stdout), (0, "200 404 200 200\n"), done.stderr)


class SlowClientTests(unittest.TestCase):
    def test_a_large_answer_is_sent_from_the_table_and_not_from_a_copy(self):
        from interpreter import dispatch, server
        body, sent = bytes(3 * server.FIRST_WRITE + 5), []
        host = server.Server.__new__(server.Server)
        host.send = lambda sock, data: sent.append(data)
        for method in ("GET", "HEAD"):
            sent.clear()
            host.write(None, dispatch.Response(200, [("ETag", '"a"')], body), method, False)
            whole = b"".join(bytes(part) for part in sent)
            head, _, got = whole.partition(b"\r\n\r\n")
            self.assertIn(b"Content-Length: %d" % len(body), head)
            self.assertEqual(got, body if method == "GET" else b"")
            # what is made for this client is the head and the first part alone
            self.assertLess(sum(len(part) for part in sent if not isinstance(part, memoryview)), server.FIRST_WRITE + 1000)
            for part in sent:
                self.assertTrue(not isinstance(part, memoryview) or part.obj is body)


class RefusedTests(unittest.TestCase):
    def test_another_packages_source_is_never_served(self):
        """The second review of X-1366: `inner/src` beside inner/project.yaml, and a folder that holds a package."""
        with tempfile.TemporaryDirectory(prefix="fortis-site-") as directory:
            write_site(directory)
            main = os.path.join(directory, "src", "main.ft")
            with open(main, encoding="utf-8") as f:
                program = f.read()
            for folder, package in (("inner/src", "inner"), ("web", "web/inner")):
                for path in ("project.yaml", "src/main.ft"):
                    at = os.path.join(directory, *package.split("/"), *path.split("/"))
                    os.makedirs(os.path.dirname(at), exist_ok=True)
                    with open(at, "w", encoding="utf-8", newline="") as f:
                        f.write(MANIFEST.replace("name: site", "name: inner") if path == "project.yaml" else "func main() {\n}\n")
                with open(main, "w", encoding="utf-8", newline="") as f:
                    f.write(program.replace('"public"', f'"{folder}"'))
                done = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), "run", "--format", "json", directory], capture_output=True, encoding="utf-8", timeout=120)
                self.assertEqual(done.returncode, 1, done.stderr)
                self.assertIn(f"cannot be served: {package}: it holds a project.yaml, so it is a package", done.stderr)

    def test_a_folder_that_cannot_be_served_stops_the_run_and_the_tests(self):
        with tempfile.TemporaryDirectory(prefix="fortis-site-") as directory:
            write_site(directory)
            with open(os.path.join(directory, "public", ".env"), "w", encoding="utf-8", newline="") as f:
                f.write("KEY=1")
            env = {**os.environ, "APP__PORT": str(free_port()), "PYTHONUTF8": "1"}
            for command in ("check", "run", "test"):
                done = subprocess.run([sys.executable, "-I", str(ROOT / "bin" / "fortis"), command, "--format", "json", directory], capture_output=True, encoding="utf-8", env=env, timeout=120)
                if command == "check":
                    self.assertEqual((done.returncode, done.stdout), (0, ""), done.stderr)
                    continue
                self.assertEqual(done.returncode, 1, done.stderr)
                lines = [json.loads(x) for x in (done.stdout + done.stderr).splitlines() if x.startswith("{")]
                self.assertEqual([(r["code"], r["line"], r["column"], r["fields"]["entry"]) for r in lines], [("E-APP-001", 26, 3, "files")])
                self.assertIn("public/.env: its name starts with `.`", lines[0]["message"])
                self.assertIn("1 finding; not run", done.stderr)


if __name__ == "__main__":
    unittest.main()
