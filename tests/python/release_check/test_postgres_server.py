"""The gate's PostgreSQL server (conformance/tools/postgres_server.py; X-1407, P-D17): the URL first, then a container
of its own from an image already present, else a loud skip; a container it starts is removed by its ID alone, and no
container is ever listed, chosen or stopped by name."""
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import support  # noqa: F401  (puts conformance/tools on the path)
import postgres_server as ps


def answer(code=0, out=""):
    return subprocess.CompletedProcess([], code, out, "")


class Availability(unittest.TestCase):
    def test_the_url_needs_nothing_else(self):
        with patch.object(ps, "docker", side_effect=AssertionError("docker asked")):
            self.assertIsNone(ps.availability({"FORTIS_POSTGRES_URL": "postgres://a@127.0.0.1/b"}))

    def test_without_docker_or_the_image_the_step_has_no_server(self):
        with patch.object(ps.shutil, "which", return_value=None):
            self.assertEqual(ps.availability({}), ps.SKIP)
        with patch.object(ps, "docker", side_effect=lambda *a, **k: answer(1) if a[0] == "image" else answer()):
            self.assertEqual(ps.availability({}), ps.SKIP)
            self.assertIsNone(ps.availability({"FORTIS_POSTGRES_PULL": "1"}))
        with patch.object(ps, "docker", return_value=answer()):
            self.assertIsNone(ps.availability({}))

    def test_a_hung_docker_is_a_failed_command_not_a_hang(self):
        def hang(*args, **kwargs):
            raise subprocess.TimeoutExpired(args, kwargs.get("timeout"))
        with patch.object(ps.shutil, "which", return_value="/bin/docker"), patch.object(ps.subprocess, "run", side_effect=hang):
            self.assertEqual(ps.docker("version").returncode, 124)


class Container(unittest.TestCase):
    def test_its_own_container_is_made_on_loopback_and_removed_by_id(self):
        calls = []

        def fake(*args, **kwargs):
            calls.append(args)
            if args[0] == "run":
                return answer(out="c0ffee\n")
            if args[0] == "port":
                return answer(out="127.0.0.1:54321\n")
            return answer()
        with tempfile.TemporaryDirectory() as folder, patch.object(ps, "docker", side_effect=fake), patch.object(ps, "answers", return_value=True):
            run_dir = Path(folder) / "run-7"
            with ps.Server(run_dir, environ={}) as server:
                self.assertTrue(server.url.startswith("postgres://fortis:"))
                self.assertTrue(server.url.endswith("@127.0.0.1:54321/postgres?sslmode=disable"))
                self.assertEqual((run_dir / "container").read_text(encoding="utf-8").splitlines()[0], "c0ffee")
            self.assertFalse((run_dir / "container").exists())
        run = next(c for c in calls if c[0] == "run")
        self.assertIn("127.0.0.1::5432", run)
        self.assertEqual(run[run.index("--name") + 1].rsplit("-", 1)[0], "fortis-gate-pg-run-7")
        self.assertIn("--rm", run)
        self.assertIn(("rm", "--force", "c0ffee"), calls)
        # never a listing, never a stop by name or pattern
        self.assertFalse([c for c in calls if c[0] in ("ps", "container", "stop", "kill") or "--filter" in c])

    def test_a_server_that_never_answers_is_reported_and_still_removed(self):
        calls = []

        def fake(*args, **kwargs):
            calls.append(args)
            return {"run": answer(out="dead\n"), "port": answer(out="127.0.0.1:1\n"), "inspect": answer(out="exited\n"),
                    "logs": answer(out="FATAL: no space\n")}.get(args[0], answer())
        with tempfile.TemporaryDirectory() as folder, patch.object(ps, "docker", side_effect=fake), \
                patch.object(ps, "answers", return_value=False), patch.object(ps, "WAIT_SECONDS", 0.2):
            with self.assertRaises(RuntimeError) as caught:
                with ps.Server(Path(folder) / "run-8", environ={}):
                    pass
        self.assertIn("state exited", str(caught.exception))
        self.assertIn("FATAL: no space", str(caught.exception))
        self.assertIn(("rm", "--force", "dead"), calls)

    def test_the_url_is_used_as_given(self):
        with patch.object(ps, "docker", side_effect=AssertionError("docker asked")):
            with ps.Server(Path("unused"), environ={"FORTIS_POSTGRES_URL": "postgres://a:b@db.example/c"}) as server:
                self.assertEqual(server.url, "postgres://a:b@db.example/c")
                self.assertIsNone(server.container)

    def test_a_database_url_keeps_the_server_and_names_another_database(self):
        self.assertEqual(ps.url_with_database("postgres://fortis:p%40ss@127.0.0.1:5432/postgres?sslmode=disable", "fortis_gate_x"),
                         "postgres://fortis:p%40ss@127.0.0.1:5432/fortis_gate_x?sslmode=disable")


if __name__ == "__main__":
    unittest.main()
