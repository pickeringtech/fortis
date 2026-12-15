"""Platform 2.3, 4.1 (v0.3 R1, R5, R10, R11; X-923): each program of tests/cases/http/serve.json, served for real by
`fortis run` on a loopback port, answers the table's requests with exactly the table's responses (the status, the
headers that matter and the body, byte for byte), writes one access record per request and a record for each
`request.log` call, and exits 0 on SIGTERM. compiler/crates/fortisc/tests/http_backends.rs sends the same requests to
the VM and to the interpreter, so every backend gives the table's answers.

A row's input names the program and its `run` call, which the harness serves on a free port: by default it inserts
`port:` after the call's `network` argument, and a row's `served` text, with `{port}` in it, replaces the call instead.
A row may name a `package` directory instead of a `program`, with the `entry` module file that holds the call (D-1056).
`environment` sets variables for the program (the secrets it reads), and the expectation's `absent` lists text that no
byte the program writes may hold: standard output, standard error, and every response's headers and body (R9, R19);
its `present` lists text they must hold (the state's cleanup record after SIGTERM, Platform 2.3; D-1125).
`replace` lists further `[old, new]` texts to write in (each must be there), and `tls` says the program serves HTTPS
with the test material of tests/fixtures/tls, so the harness sends its requests over TLS trusting the test authority
(X-942). `backends` names the backends a row is for, when they answer differently (a defect, LR 10.8; D-1039); without
it a row is for every backend. A request with `"hold": true` is sent and left running: the harness goes on once its
handler has written a `request.log` record naming it, or, with `"until": "access"`, once the host has written its
access record, which it writes as the answer is made and before any byte of it is sent, so a stop never starts before
the answer has begun however loaded the machine is (D-2558); its answer is never read; the expectation's
`exits_at_deadline` is the head's `shutdownDeadline` (the program must declare it), and the process must exit after
SIGTERM no sooner than that and before it plus the host's grace and a margin for a loaded machine (`exit_window`; a
request still running at the shutdown deadline, D-1038, D-1040).

Run as a script with `--observe NAME`, it prints what the interpreter answers to that row's requests, to write a new
row's expectations from."""
import http.client
import json
import os
import random
import re
import shutil
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

from support import ROOT, read_cases, table_tests
import hostcmd   # how a served program is asked to stop on this host (X-1232)

GENERATED = "<generated>"
# the test authority that signed the certificate a row served over HTTPS presents (tests/fixtures/tls; X-942)
AUTHORITY = os.path.join(str(ROOT), "tests", "fixtures", "tls", "authority.pem")


def free_port() -> int:
    """A port no listener holds now, drawn from 20000 to 32767, below the range the operating system lends outgoing
    connections (from 32768 on Linux, 49152 on macOS), so the many connections of gates sharing a machine do not take
    it before the program binds it (D-1041). Another harness may still draw it: `serve` then tries a fresh one."""
    for _ in range(500):
        port = random.randint(20000, 32767)
        with socket.socket() as s:
            try:
                s.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port
    raise AssertionError("no free port from 20000 to 32767")


PORT_UNAVAILABLE = "runtime.port_unavailable"
ATTEMPTS = 5


def _family(pid: int) -> list:
    """`pid` and every process below it (Linux's /proc)."""
    out, todo = [], [pid]
    while todo:
        p = todo.pop()
        out.append(p)
        try:
            for tid in os.listdir(f"/proc/{p}/task"):
                with open(f"/proc/{p}/task/{tid}/children", encoding="ascii") as f:
                    todo.extend(int(c) for c in f.read().split())
        except OSError:
            pass
    return out


def below(pid: int, listeners: str, processes: str) -> bool:
    """Whether one of the LISTENERS (lsof's `-Fp` lines, `pPID`) is process `pid` or one below it, by PROCESSES (ps's
    `pid ppid` lines)."""
    parent = dict(tuple(map(int, line.split())) for line in processes.splitlines() if line.strip())
    for line in listeners.splitlines():
        p, seen = int(line[1:]) if line.startswith("p") else None, set()
        while p is not None and p not in seen:
            if p == pid:
                return True
            seen.add(p)
            p = parent.get(p)
    return False


def listening(pid: int, port: int):
    """Whether process `pid`, or one below it, holds a listening TCP socket on `port`, as Linux's /proc says, or macOS's
    lsof and ps: so the harness talks to the row's program and never to another process that took the port (D-1041,
    D-2274). None where the system has neither, and the harness then trusts any listener."""
    if sys.platform == "darwin":
        try:
            lsof = subprocess.run(["/usr/sbin/lsof", "-nP", f"-iTCP:{port}", "-sTCP:LISTEN", "-Fp"], capture_output=True, text=True, timeout=20, encoding="utf-8")
            ps = subprocess.run(["/bin/ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True, timeout=20, encoding="utf-8")
        except (OSError, subprocess.TimeoutExpired):
            return None
        return below(pid, lsof.stdout, ps.stdout)
    if not os.path.isdir("/proc/net"):
        return None
    inodes = set()
    for table in ("/proc/net/tcp", "/proc/net/tcp6"):
        try:
            with open(table, encoding="ascii") as f:
                lines = f.read().splitlines()[1:]
        except OSError:
            continue
        for line in lines:
            fields = line.split()
            if len(fields) > 9 and fields[3] == "0A" and int(fields[1].rsplit(":", 1)[1], 16) == port:
                inodes.add(fields[9])
    if pid != os.getpid():
        # a program just started still shows its parent's files for a moment on some kernels (6.10), until its exec has
        # closed them: a listener this process holds is never the program's (D-2280)
        inodes -= _sockets(os.getpid())
    return any(inodes & _sockets(p) for p in (_family(pid) if inodes else []))


def _sockets(pid: int) -> set:
    """The inodes of the sockets process `pid` holds open (Linux's /proc)."""
    out = set()
    try:
        fds = os.listdir(f"/proc/{pid}/fd")
    except OSError:
        return out
    for fd in fds:
        try:
            link = os.readlink(f"/proc/{pid}/fd/{fd}")
        except OSError:
            continue
        if link.startswith("socket:["):
            out.add(link[8:-1])
    return out


class PortTaken(Exception):
    """The served program could not bind the port it was given: another process took it after it was drawn."""


def serve(command, case_input):
    """`serve_once` on a fresh port, again when the program could not bind the one it was given (D-1041): whatever
    answered on that port then was not the row's program, so nothing it answered is judged."""
    for _ in range(ATTEMPTS):
        try:
            return serve_once(command, case_input, free_port())
        except PortTaken:
            continue
    raise AssertionError(f"the program could not bind any of {ATTEMPTS} free ports")


def send(port, req, tls=False):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=20) if not tls else http.client.HTTPSConnection(
        "127.0.0.1", port, timeout=20, context=ssl.create_default_context(cafile=AUTHORITY))
    body = req.get("body")
    c.request(req["method"], req["target"], body=body.encode("utf-8") if body is not None else None, headers=req.get("headers", {}))
    r = c.getresponse()
    headers = {k.lower(): v for k, v in r.getheaders()}
    out = {"status": r.status, "headers": {k: headers.get(k) for k in ("content-type", "x-request-id", "allow", "www-authenticate")},
           "body": r.read().decode("utf-8", "replace")}
    c.close()
    return out, "".join(f"{k}: {v}\n" for k, v in r.getheaders()) + out["body"]


def hold(port, req, err_path):
    """Send a held request and leave it running once its handler has logged (D-1038), or, with `"until": "access"`,
    once its answer has begun (the host's access record; D-2558): the open socket."""
    c = socket.create_connection(("127.0.0.1", port), timeout=20)
    rid = req.get("headers", {}).get("X-Request-Id", "")
    kind = "access" if req.get("until") == "access" else "log"
    c.sendall(f"{req['method']} {req['target']} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\nX-Request-Id: {rid}\r\n\r\n".encode("ascii"))
    until = time.monotonic() + 60       # a loaded machine may take seconds to make a large answer
    while time.monotonic() < until:
        with open(err_path, encoding="utf-8", errors="replace") as f:
            for line in f:
                if line.startswith("{"):
                    try:
                        r = json.loads(line)
                    except ValueError:
                        continue
                    if r.get("kind") == kind and r.get("request") == rid:
                        return c
        time.sleep(0.02)
    raise AssertionError(f"the held request {rid} never started" if kind == "log" else f"the held request {rid}'s answer never began")


def serve_once(command, case_input, port):
    """Serve the row's program with `command` (a list, the program's path appended) on `port`, send its requests,
    stop it with SIGTERM: (responses, exit status, the JSON records it wrote to standard error, everything it wrote:
    both output streams and every response's headers and body, and the seconds it took to exit after SIGTERM).
    Raises `PortTaken` when the program could not bind the port."""
    # a package (D-1056): its directory, and the module whose text holds the `run` call
    package = case_input.get("package")
    name = os.path.join(package, case_input["entry"]) if package else case_input["program"]
    with open(os.path.join(str(ROOT), name), encoding="utf-8") as f:
        src = f.read()
    run = case_input["run"]
    if run not in src:
        raise AssertionError(f"`{run}` is not in {name}")
    served = case_input.get("served")
    src = src.replace(run, served.replace("{port}", str(port)) if served else run.replace("(network, ", f"(network, port: {port}, ", 1))
    for old, new in case_input.get("replace", []):
        if old not in src:
            raise AssertionError(f"`{old}` is not in {name}")
        src = src.replace(old, new.replace("{port}", str(port)))
    env = dict(os.environ, **case_input.get("environment", {}))
    with tempfile.TemporaryDirectory() as tmp:
        if package:
            prog = os.path.join(tmp, os.path.basename(package))
            shutil.copytree(os.path.join(str(ROOT), package), prog)
            entry = os.path.join(prog, case_input["entry"])
        else:
            prog = entry = os.path.join(tmp, os.path.basename(case_input["program"]))
        with open(entry, "w", encoding="utf-8", newline="") as f:
            f.write(src)
        err_path = os.path.join(tmp, "stderr.txt")
        err_file = open(err_path, "w", encoding="utf-8", newline="")
        p = subprocess.Popen(command + [prog], cwd=str(ROOT), stdout=subprocess.PIPE, stderr=err_file, text=True, encoding='utf-8', env=env,
                             **hostcmd.served())
        held = []
        try:
            deadline = time.monotonic() + 90
            while True:
                try:
                    # the program's own listener, where the system can say whose a listener is; else any
                    owned = listening(p.pid, port)
                    if owned is False:
                        raise OSError("not listening yet")
                    socket.create_connection(("127.0.0.1", port), timeout=0.2).close()
                    break
                except OSError:
                    if p.poll() is not None:
                        early, _ = p.communicate()
                        with open(err_path, encoding="utf-8", errors="replace") as f:
                            early += f.read()
                        if PORT_UNAVAILABLE in early:
                            raise PortTaken()
                        raise AssertionError(f"the program ended before it served: {early}")
                    if time.monotonic() > deadline:
                        raise AssertionError("the program never bound its port")
                    time.sleep(0.05)
            sent = []
            failed = None          # judged once the program's own records say whether it held the port
            try:
                for r in case_input["requests"]:
                    if r.get("hold"):
                        held.append(hold(port, r, err_path))
                    else:
                        sent.append(send(port, r, case_input.get("tls", False)))
            except Exception as e:  # noqa: BLE001
                failed = e
            hostcmd.shutdown(p)
            stopping = time.monotonic()
            out, _ = p.communicate(timeout=60)
            took = time.monotonic() - stopping
        finally:
            if p.poll() is None:
                p.kill()
                p.communicate()
            for c in held:
                c.close()
            err_file.close()
        with open(err_path, encoding="utf-8", errors="replace") as f:
            err = f.read()
    if PORT_UNAVAILABLE in out + err:
        raise PortTaken()          # another process held the port, and the answers were not the program's
    if failed is not None:
        raise failed
    records = []
    for line in err.splitlines():
        if line.startswith("{"):
            try:
                records.append(json.loads(line))
            except ValueError:
                pass
    written = "\n".join([out, err] + [raw for _, raw in sent])
    return [r for r, _ in sent], p.returncode, records, written, took


def observed(responses, code, records, written, took):
    """What a backend did, in the table's form."""
    access = [[r["request"], r["route"], r["status"]] for r in records if r.get("kind") == "access"]
    logs = [[r["message"], r["request"], r["route"], r.get("fields", {})] for r in records if r.get("kind") == "log" and "request" in r]
    return {"responses": responses, "access": access, "logs": logs, "exit": code, "written": written, "took": took}


def deadline_seconds(text: str) -> float:
    """A `shutdownDeadline:` literal's seconds: `1s`, `500ms`."""
    return int(text[:-2]) / 1000 if text.endswith("ms") else float(int(text[:-1]))


def exit_window(deadline: str):
    """When a process whose request is still running at its shutdown deadline exits after SIGTERM (D-1038, D-1040):
    not before the deadline, and by the deadline, the host's 200 ms grace and `MARGIN` seconds, which a loaded machine
    may take to finish the exit; a process that waited for the handler would never exit."""
    s = deadline_seconds(deadline)
    return s, s + GRACE + MARGIN


GRACE = 0.2          # fortis-runtime's relay ends the process this long after the deadline (DEADLINE_GRACE)
MARGIN = 40.0        # below the harness's 60 s wait for the exit, so a process that never exits still fails


def check(test, expect, got):
    test.assertEqual(got["exit"], expect["exit"])
    if "exits_at_deadline" in expect:
        low, high = exit_window(expect["exits_at_deadline"])
        test.assertGreaterEqual(got["took"], low)
        test.assertLess(got["took"], high)
    test.assertEqual(len(got["responses"]), len(expect["responses"]))
    for i, (want, have) in enumerate(zip(expect["responses"], got["responses"])):
        where = f"request {i}"
        test.assertEqual(have["status"], want["status"], where)
        for k, v in want["headers"].items():
            if v == GENERATED:
                test.assertRegex(have["headers"][k] or "", r"^[0-9a-f]{32}$", where)
            else:
                test.assertEqual(have["headers"][k], v, f"{where}: {k}")
        if "body" in want:
            test.assertEqual(have["body"], want["body"], where)
        for line in want.get("lines", []):
            test.assertIn(line, have["body"].splitlines(), where)
    test.assertEqual([[GENERATED if re.fullmatch(r"[0-9a-f]{32}", a[0]) else a[0], a[1], a[2]] for a in got["access"]], expect["access"])
    test.assertEqual(got["logs"], expect["logs"])
    for text in expect.get("absent", []):
        test.assertNotIn(text, got["written"])
    for text in expect.get("present", []):
        test.assertIn(text, got["written"])


INTERPRETER = [sys.executable, "-I", os.path.join(str(ROOT), "bin", "fortis"), "run"]


class Backends(unittest.TestCase):
    pass


def _row(self, case_input, expect):
    if "interpreter" not in case_input.get("backends", ["interpreter"]):
        self.skipTest("the row is for other backends")
    if "exits_at_deadline" in expect:
        with open(os.path.join(str(ROOT), case_input["program"]), encoding="utf-8") as f:
            self.assertIn(f"shutdownDeadline: {expect['exits_at_deadline']}", f.read(), "the head's deadline is the row's")
    check(self, expect, observed(*serve(INTERPRETER, case_input)))


table_tests(Backends, "http/serve.json", _row)


class Ports(unittest.TestCase):
    """D-1041: a port another process takes between the draw and the program's bind is never judged as the program's;
    the harness serves again on a fresh port. The holder binds the address the program listens on (loopback): only
    Linux refuses a specific address beside a socket on the wildcard, and BSD's (macOS's) rules let the program bind
    there (D-2210)."""

    def row(self):
        return next(r for r in read_cases("http/serve.json") if r["name"] == "tally")

    def test_d1041_a_port_drawn_is_below_the_ephemeral_range_and_free(self):
        for _ in range(20):
            port = free_port()
            self.assertTrue(20000 <= port <= 32767, port)

    def test_d1041_a_port_another_process_holds_is_reported_as_taken(self):
        with socket.socket() as holder:
            holder.bind(("127.0.0.1", 0))
            with self.assertRaises(PortTaken):
                serve_once(INTERPRETER, self.row()["input"], holder.getsockname()[1])

    def test_d1041_another_processs_listener_is_never_taken_for_the_program(self):
        # it accepts and closes every connection, as another harness's program might as it stops
        with socket.socket() as holder:
            holder.bind(("127.0.0.1", 0))
            holder.listen(16)
            self.assertFalse(listening(os.getpid() + 10**7, holder.getsockname()[1]) is True)
            if listening(os.getpid(), holder.getsockname()[1]) is not None:
                self.assertTrue(listening(os.getpid(), holder.getsockname()[1]))
            with self.assertRaises(PortTaken):
                serve_once(INTERPRETER, self.row()["input"], holder.getsockname()[1])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux's /proc")
    def test_d2280_the_harnesss_own_listener_is_never_the_programs(self):
        # a program that shows it among its files, as one just started may: here it is its standard input
        with socket.socket() as holder:
            holder.bind(("127.0.0.1", 0))
            holder.listen(1)
            port = holder.getsockname()[1]
            p = subprocess.Popen(["sleep", "60"], stdin=holder)
            try:
                self.assertEqual((listening(p.pid, port), listening(os.getpid(), port)), (False, True))
            finally:
                p.kill()
                p.wait()

    def test_d2274_a_listener_is_the_programs_when_it_or_a_process_above_it_is(self):
        processes = "    1     0\n  500     1\n  501   500\n  502   501\n  900     1\n"
        for listeners, ours in (("p500\nf3\n", True), ("p502\nf7\n", True), ("p900\nf3\n", False), ("p900\nf3\np501\nf4\n", True), ("", False), ("p77\nf3\n", False)):
            with self.subTest(listeners=listeners):
                self.assertEqual(below(500, listeners, processes), ours)

    def test_d1041_serve_tries_a_fresh_port_after_a_taken_one(self):
        global free_port
        holder = socket.socket()
        holder.bind(("127.0.0.1", 0))
        drawn = iter([holder.getsockname()[1]])
        real = free_port
        free_port = lambda: next(drawn, None) or real()   # noqa: E731  (the first draw is the held port)
        try:
            check(self, self.row()["expect"], observed(*serve(INTERPRETER, self.row()["input"])))
        finally:
            free_port = real
            holder.close()


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--observe":
        row = next(r for r in read_cases("http/serve.json") if r["name"] == sys.argv[2])
        seen = observed(*serve(INTERPRETER, row["input"]))
        del seen["written"], seen["took"]
        print(json.dumps(seen, indent=1))
    else:
        unittest.main()
