#!/usr/bin/env python3
"""The PostgreSQL server the gate's `postgres` step runs against (Platform 5.2; X-1407, P-D17).

It finds a server in this order:

1. **`FORTIS_POSTGRES_URL`**, when set: a server someone provides (GitHub Actions' service container on the Linux job).
   The URL's user needs `CREATEDB`: each run makes databases of its own (`fresh_database`) and drops them at the end,
   and reads, changes and drops nothing else.
2. **A container of its own**, when Docker answers and the image `postgres:17-alpine` is already present (it is pulled
   only with `FORTIS_POSTGRES_PULL=1`): a unique name and a run label, a port on loopback that the system chooses (so
   the container never takes or reaches 5432, and never meets anyone's other servers), its data on a tmpfs, a random
   password. Its ID is recorded in the run's directory; the server is waited for with a 60-second deadline (on timeout
   the container's state and the last 20 lines of its log are reported); and in a `finally`, and on SIGINT and
   SIGTERM, that ID and nothing else is removed (`docker rm --force ID`). It never lists containers to choose one, and
   never stops anything by name or pattern (AGENTS.md). A run that is killed outright leaves its container named in
   the run's report, for a person to remove.
3. **Otherwise none**: `availability()` gives the reason, which the gate prints at the start of its run and in its
   closing list, and records in its report's `skipped`. A skip is never a pass: release_record.py refuses a Linux
   x86-64 full gate that skipped the step.

    python3 -I conformance/tools/postgres_server.py --check     the reason there is no server, or `available`
    python3 -I conformance/tools/postgres_server.py --serve S   a server for S seconds: prints its URL, then waits
"""
from __future__ import annotations

import argparse
import json
import os
import secrets
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path
from typing import Optional

ROOT = Path(__file__).resolve().parents[2]
IMAGE = "postgres:17-alpine"
SKIP = "no PostgreSQL server: set FORTIS_POSTGRES_URL, or install Docker and the image postgres:17-alpine"
WAIT_SECONDS = 60
DOCKER_SECONDS = 30


def docker(*args: str, seconds: float = DOCKER_SECONDS) -> subprocess.CompletedProcess:
    """One docker command under its deadline; a missing or hung docker is a failed command, never a hang."""
    exe = shutil.which("docker")
    if exe is None:
        return subprocess.CompletedProcess(["docker", *args], 127, "", "docker is not installed")
    try:
        return subprocess.run([exe, *args], capture_output=True, text=True, timeout=seconds, encoding="utf-8", errors="replace")
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(["docker", *args], 124, "", f"docker {args[0]} passed its {seconds}-second deadline")
    except OSError as e:
        return subprocess.CompletedProcess(["docker", *args], 126, "", str(e))


def availability(environ=None) -> Optional[str]:
    """None when the step has a server (the URL, or Docker and the image), else the reason it has none. Asks Docker
    only whether it answers and whether the image is present: nothing is started."""
    environ = os.environ if environ is None else environ
    if environ.get("FORTIS_POSTGRES_URL"):
        return None
    if docker("version", "--format", "{{.Server.Version}}").returncode != 0:
        return SKIP
    if docker("image", "inspect", "--format", "{{.Id}}", IMAGE).returncode != 0 and environ.get("FORTIS_POSTGRES_PULL") != "1":
        return SKIP
    return None


def interpreter_modules():
    sys.path.insert(0, str(ROOT))
    from interpreter import data, postgres  # noqa: E402
    return data, postgres


def answers(url: str) -> bool:
    """Whether the server at `url` accepts a connection and answers `SELECT 1`."""
    data, _ = interpreter_modules()
    try:
        database = data.open_postgres(url, 1, None, None, False)
    except data.DataError:
        return False
    try:
        db = database.connect()
        try:
            db.query("SELECT 1 AS ready", [])
        finally:
            db.close()
        return True
    except data.DataError:
        return False
    finally:
        database.pool.close_idle()


class Server:
    """A server for one run: the URL's, or a container of the run's own. Use as a context manager; `url` is the
    administrative URL (its user may create databases)."""

    def __init__(self, run_dir: Path, prefix: str = "fortis-gate-pg", environ=None):
        self.environ = os.environ if environ is None else environ
        self.run_dir, self.prefix = Path(run_dir), prefix
        self.container: Optional[str] = None
        self.url: Optional[str] = None
        self.own = False
        self._signals = {}

    def __enter__(self) -> "Server":
        try:
            self.start()
        except BaseException:
            self.stop()
            raise
        return self

    def __exit__(self, *exc) -> None:
        self.stop()

    def start(self) -> None:
        given = self.environ.get("FORTIS_POSTGRES_URL")
        if given:
            self.url = given
            return
        why = availability(self.environ)
        if why:
            raise RuntimeError(why)
        if docker("image", "inspect", "--format", "{{.Id}}", IMAGE).returncode != 0:
            pulled = docker("pull", IMAGE, seconds=600)
            if pulled.returncode != 0:
                raise RuntimeError(f"docker pull {IMAGE} failed: {pulled.stderr.strip()[-300:]}")
        run = self.run_dir.name or "run"
        name = f"{self.prefix}-{run}-{secrets.token_hex(4)}"
        password = secrets.token_hex(16)
        self.run_dir.mkdir(parents=True, exist_ok=True)
        self._trap()
        started = docker("run", "--detach", "--rm", "--name", name, "--label", f"fortis.gate.run={run}",
                         "--publish", "127.0.0.1::5432", "--tmpfs", "/var/lib/postgresql/data",
                         "--env", "POSTGRES_USER=fortis", "--env", f"POSTGRES_PASSWORD={password}", IMAGE, seconds=120)
        if started.returncode != 0 or not started.stdout.strip():
            raise RuntimeError(f"docker run failed: {started.stderr.strip()[-300:]}")
        self.container = started.stdout.strip().splitlines()[-1]
        self.own = True
        (self.run_dir / "container").write_text(f"{self.container}\n{name}\n", encoding="utf-8", newline="")
        port = docker("port", self.container, "5432/tcp")
        address = next((line.strip() for line in port.stdout.splitlines() if line.strip().startswith("127.0.0.1:")), "")
        if port.returncode != 0 or not address:
            raise RuntimeError(f"the container {name} publishes no loopback port: {port.stdout.strip()} {port.stderr.strip()}")
        self.url = f"postgres://fortis:{password}@{address}/postgres?sslmode=disable"
        deadline = time.monotonic() + WAIT_SECONDS
        while time.monotonic() < deadline:
            if answers(self.url):
                return
            time.sleep(0.5)
        state = docker("inspect", "--format", "{{.State.Status}}", self.container).stdout.strip() or "unknown"
        log = docker("logs", "--tail", "20", self.container)
        raise RuntimeError(f"the container {name} did not answer within {WAIT_SECONDS} s (state {state}); its last lines:\n"
                           + (log.stdout + log.stderr).strip())

    def _trap(self) -> None:
        """SIGINT and SIGTERM remove the container before the run ends."""
        def handler(signum, frame):
            self.stop()
            previous = self._signals.get(signum)
            if callable(previous):
                previous(signum, frame)
            raise SystemExit(128 + signum)
        for signum in (signal.SIGINT, signal.SIGTERM):
            try:
                self._signals[signum] = signal.signal(signum, handler)
            except ValueError:            # not the main thread: the finally still removes it
                pass

    def stop(self) -> None:
        """Removes this run's container, by its ID, and nothing else."""
        if self.container:
            removed = docker("rm", "--force", self.container, seconds=60)
            if removed.returncode == 0:
                marker = self.run_dir / "container"
                if marker.exists():
                    marker.unlink()
                self.container = None
            else:
                print(f"postgres_server: could not remove container {self.container}: {removed.stderr.strip()}", file=sys.stderr)
        for signum, previous in self._signals.items():
            try:
                signal.signal(signum, previous)
            except (ValueError, TypeError):
                pass
        self._signals = {}

    def fresh_database(self, label: str) -> "Fresh":
        return Fresh(self.url, label)


def url_with_database(url: str, database: str) -> str:
    """`url` with its database replaced (the URL's own settings kept)."""
    _, postgres = interpreter_modules()
    from urllib.parse import quote
    t = postgres.parse_url(url)
    host = f"[{t.host}]" if ":" in t.host else t.host
    password = (":" + quote(t.password, safe="")) if t.password is not None else ""
    return (f"postgres://{quote(t.user, safe='')}{password}@{host}:{t.port}/{quote(database, safe='')}"
            f"?sslmode={'verify-full' if t.tls else 'disable'}")


class Fresh:
    """A database of the run's own, `fortis_gate_<label>_<8 hex>`, made through the administrative URL and dropped
    by `drop`. It reads, changes and drops nothing else."""

    def __init__(self, admin_url: str, label: str):
        data, _ = interpreter_modules()
        self.admin_url = admin_url
        self.name = f"fortis_gate_{label}_{secrets.token_hex(4)}"
        self.url = url_with_database(admin_url, self.name)
        self._admin(f'CREATE DATABASE "{self.name}"')

    def _admin(self, sql: str) -> None:
        data, _ = interpreter_modules()
        database = data.open_postgres(self.admin_url, 1, None, None, False)
        try:
            db = database.connect()
            try:
                db._session.simple(sql)
            finally:
                db.close()
        finally:
            database.pool.close_idle()

    def drop(self) -> None:
        self._admin(f'DROP DATABASE IF EXISTS "{self.name}" WITH (FORCE)')


def main(argv) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--check", action="store_true", help="print the reason there is no server, or `available`")
    ap.add_argument("--serve", type=float, metavar="SECONDS", help="start a server, print its URL, and keep it SECONDS at most")
    ap.add_argument("--run-dir", default=str(ROOT / "build" / "postgres" / f"serve-{os.getpid()}"))
    ap.add_argument("--prefix", default="fortis-gate-pg", help="the container name's prefix")
    a = ap.parse_args(argv)
    if a.check:
        why = availability()
        print(why or "available")
        return 0 if why is None else 1
    if a.serve:
        with Server(Path(a.run_dir), a.prefix) as server:
            print(json.dumps({"url": server.url, "container": server.container}), flush=True)
            deadline = time.monotonic() + a.serve
            try:
                while time.monotonic() < deadline:
                    if sys.stdin.closed:
                        break
                    time.sleep(1)
            except KeyboardInterrupt:
                pass
        return 0
    ap.print_help()
    return 2


if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
