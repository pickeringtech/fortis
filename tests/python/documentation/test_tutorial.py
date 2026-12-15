"""The guide's tutorial and its check (conformance/tools/tutorial_check.py, X-1376): how a page's steps are marked and read,
what a shown output matches, how a quoted file is changed and saved, and a small tutorial run for real in terminals of its
own. The gate's showcase step runs the whole tutorial."""
import os
import shutil
import sys
import tempfile
import textwrap
import unittest
from unittest import mock

from support import ROOT
import docset_check as docset
import tutorial_check as tutorial

PAGE = "docs/guide/first-service.md"
FENCE = "```"


def page(text):
    return textwrap.dedent(text).replace("~~~", FENCE)


class Steps(unittest.TestCase):
    def test_each_kind_of_step_is_read_with_its_block(self):
        found, problems = tutorial.steps("t.md", page("""\
            <!-- tutorial: run -->
            ~~~sh
            fortis new notes --web
            ~~~

            ~~~text
            cd notes
            ~~~
            <!-- tutorial: start -->
            ~~~sh
            fortis run .
            ~~~
            <!-- tutorial: output -->
            ~~~text
            access: GET /notes/1 200
            ~~~
            <!-- tutorial: stop -->
            <!-- tutorial: src/main.ft shows -->
            ~~~fortis
            import x
            ~~~
            <!-- tutorial: src/main.ft becomes -->
            ~~~fortis
            import y
            ~~~
            """))
        self.assertEqual(problems, [])
        self.assertEqual([(s["kind"], s["file"]) for s in found],
                         [("run", None), ("start", None), ("output", None), ("stop", None), ("shows", "src/main.ft"), ("becomes", "src/main.ft")])
        self.assertEqual(found[0]["shown"], ["cd notes"])
        self.assertEqual((found[0]["line"], found[4]["lines"]), (3, ["import x"]))

    def test_a_block_that_escapes_being_run_or_a_marker_that_is_not_a_step_is_refused(self):
        for text, words in (
            ("~~~sh\nfortis run .\n~~~\n", "no step of the tutorial"),
            ("<!-- tutorial: run -->\n\n~~~sh\nfortis run .\n~~~\n", "on the line before its block"),
            ("<!-- tutorial: jump -->\n~~~sh\nfortis run .\n~~~\n", "is no step"),
            ("<!-- tutorial: ../outside.ft becomes -->\n~~~fortis\nx\n~~~\n", "a path inside the folder"),
            ("<!-- tutorial: /etc/hosts shows -->\n~~~text\nx\n~~~\n", "a path inside the folder"),
            ("<!-- tutorial: start -->\n~~~sh\nfortis run .\nfortis test .\n~~~\n", "holds one command"),
            ("<!-- tutorial: output -->\n~~~sh\nok\n~~~\n", "a `text` block"),
            ("<!-- tutorial: stop -->\n~~~sh\nx\n~~~\n", "has no block"),
            (" <!-- tutorial: run -->\n~~~sh\nx\n~~~\n", "stands alone on its line"),
        ):
            with self.subTest(text):
                _, problems = tutorial.steps("t.md", text.replace("~~~", FENCE))
                self.assertTrue(any(words in why for _, why in problems), problems)

    def test_the_guides_tutorial_is_well_formed_and_installs_as_the_front_page_does(self):
        found, problems = tutorial.steps(PAGE, (ROOT / PAGE).read_text(encoding="utf-8"))
        self.assertEqual(problems, [])
        kinds = [s["kind"] for s in found]
        for kind in ("install", "run", "start", "output", "stop", "shows", "becomes", "adds", "container"):
            self.assertIn(kind, kinds)
        self.assertEqual(kinds[0], "install")
        install = next(s for s in found if s["kind"] == "install")
        self.assertIsNone(tutorial.Tutorial(str(ROOT), 1).step_install(install))
        # every command of the page runs, among them the ones the task names, and each started program is stopped
        commands = [line for s in found if s["kind"] in ("run", "start") for line in s["lines"]]
        for words in ("fortis new notes --web", "fortis run .", "fortis run --watch .", "fortis test .", "fortis build . --out build/notes", "./build/notes"):
            self.assertIn(words, commands)
        self.assertEqual(kinds.count("start"), kinds.count("stop"))

    def test_docset_leaves_a_tutorials_marked_blocks_to_it_and_judges_every_other(self):
        text = (ROOT / PAGE).read_text(encoding="utf-8")
        lines = text.split("\n")
        blocks = docset.fences(text)
        fortis = [b for b in blocks if b["lang"] == "fortis"]
        self.assertGreater(len(fortis), 10)
        self.assertTrue(all(docset.tutorial_step(PAGE, lines, b) for b in fortis))
        # the same marker on a page that is no tutorial is judged as any block is
        self.assertFalse(any(docset.tutorial_step("docs/guide/tour.md", lines, b) for b in fortis))
        fixtures, problems = docset.collect([PAGE])
        self.assertEqual((fixtures, problems), ([], []))


class Shown(unittest.TestCase):
    def test_times_durations_and_request_ids_are_compared_as_such(self):
        shown = ["[09:14:44] check passed in 0.8 s; started", "access: GET /notes/{id} 404 in 0.001481128s [request 7b1c2160357c1b0c9675b6c220c85138]"]
        self.assertTrue(tutorial.agrees(shown, "\x1b[2m[10:01:02] check \x1b[0mpassed in 12.3 s; started\r\n"
                                               "access: GET /notes/{id} 404 in 0.2s [request 0123456789abcdef0123456789abcdef]  \r\n\r\n"))
        for actual in ("[10:01:02] check failed in 12.3 s; started\naccess: GET /notes/{id} 404 in 0.2s [request 0123456789abcdef0123456789abcdef]\n",
                       "[10:01:02] check passed in 12.3 s; started\naccess: GET /notes/{id} 200 in 0.2s [request 0123456789abcdef0123456789abcdef]\n",
                       "[10:01:02] check passed in 12.3 s; started\naccess: GET /notes/{id} 404 in 0.2s [request 0123]\n",
                       "[10:01:02] check passed in 12.3 s; started\n"):
            with self.subTest(actual):
                self.assertFalse(tutorial.agrees(shown, actual))

    def test_an_ellipsis_is_any_text_in_its_line_and_alone_any_lines(self):
        self.assertTrue(tutorial.agrees(["built build/notes for …"], "built build/notes for aarch64-apple-darwin: 5 bytes\n"))
        self.assertFalse(tutorial.agrees(["built build/notes for …"], "built build/notes for x\nand more\n"))
        self.assertTrue(tutorial.agrees(["…", "5 passed, 0 failed"], "PASS a\nPASS b\n5 passed, 0 failed\n"))
        self.assertTrue(tutorial.agrees(["…", "5 passed, 0 failed"], "5 passed, 0 failed\n"))
        self.assertFalse(tutorial.agrees(["…", "5 passed, 0 failed"], "5 passed, 0 failed\nPASS late\n"))

    def test_the_starters_port_in_a_started_programs_output_is_the_port_it_was_given(self):
        self.assertTrue(tutorial.agrees(["serving on 127.0.0.1:8080"], "serving on 127.0.0.1:23456\n", port=23456))
        self.assertFalse(tutorial.agrees(["serving on 127.0.0.1:8080"], "serving on 127.0.0.1:8080\n", port=23456))
        self.assertEqual(tutorial.Tutorial("/x", 23456).command("curl localhost:8080/notes"), "curl localhost:23456/notes")

    def test_nothing_shown_is_nothing_printed(self):
        self.assertTrue(tutorial.agrees([], "\r\n  \n"))
        self.assertFalse(tutorial.agrees([], "a line\n"))


class Changes(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.mkdtemp(dir=ROOT / "build") if (ROOT / "build").is_dir() else tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.folder, True)
        os.makedirs(os.path.join(self.folder, "src"))
        self.file = os.path.join(self.folder, "src", "main.ft")
        with open(self.file, "w", encoding="utf-8", newline="") as f:
            f.write("import a\n\nfunc f() {\n  return\n}\n\nfunc g() {\n  return\n}\n")
        self.t = tutorial.Tutorial(self.folder, 1)

    def step(self, kind, *lines):
        return self.t.do({"kind": kind, "file": "src/main.ft", "lines": list(lines), "line": 1})

    def text(self):
        with open(self.file, encoding="utf-8") as f:
            return f.read()

    def test_a_quoted_place_is_changed_or_added_to_and_saved_with_the_next_step(self):
        self.assertIsNone(self.step("shows", "import a"))
        self.assertIsNone(self.step("becomes", "import a, b"))
        self.assertIsNone(self.step("shows", "func f() {", "  return", "}"))
        self.assertIsNone(self.step("adds", "func h() {", "}"))
        self.assertTrue(self.text().startswith("import a\n"))                 # not saved yet: the reader is still editing
        self.assertIsNone(self.t.do({"kind": "run", "lines": [], "shown": None, "line": 9}))
        self.assertEqual(self.text(), "import a, b\n\nfunc f() {\n  return\n}\n\nfunc h() {\n}\n\nfunc g() {\n  return\n}\n")

    def test_a_quote_that_is_not_there_or_is_there_twice_fails_and_a_change_needs_a_quote(self):
        self.assertIn("not in it", self.step("shows", "import b"))
        self.assertIn("in it 2 times", self.step("shows", "  return", "}"))
        self.assertIn("no `shows`", self.step("becomes", "import c"))
        self.assertIsNone(self.step("shows", "import a"))
        self.assertIsNone(self.step("becomes", "import c"))
        self.assertIn("no `shows`", self.step("adds", "import d"))       # a change uses up its quote
        self.assertIn("is not in the folder", self.t.do({"kind": "shows", "file": "src/other.ft", "lines": ["x"], "line": 1}))


@unittest.skipUnless(os.name == "posix" and sys.platform != "cygwin", "a terminal needs Linux or macOS")
class Run(unittest.TestCase):
    """A tutorial of two steps run for real: a server started in a terminal of its own, a client in another."""
    SERVER = textwrap.dedent("""\
        import http.server, os, signal, sys
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200); self.end_headers(); self.wfile.write(b"hello")
                print("got " + self.path, flush=True)
            def log_message(self, *args):
                pass
        signal.signal(signal.SIGINT, lambda *_: sys.exit(0))
        try:
            server = http.server.HTTPServer(("127.0.0.1", int(os.environ["APP__PORT"])), Handler)
        except OSError:
            print("failed runtime.port_unavailable", flush=True)
            sys.exit(1)
        server.serve_forever()
        """)
    CLIENT = "import sys, urllib.request; print(urllib.request.urlopen('http://127.0.0.1:' + sys.argv[1] + '/x').read().decode())"

    def setUp(self):
        self.folder = os.path.realpath(tempfile.mkdtemp(dir=ROOT / "build") if (ROOT / "build").is_dir() else tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.folder, True)
        for name, text in (("server.py", self.SERVER), ("client.py", self.CLIENT)):
            with open(os.path.join(self.folder, name), "w", encoding="utf-8", newline="") as f:
                f.write(text)
        self.t = tutorial.Tutorial(self.folder, tutorial.free_port())
        self.addCleanup(lambda: self.t.program and self.t.program.close())
        self.python = sys.executable

    def do(self, kind, lines=(), shown=None):
        return self.t.do({"kind": kind, "lines": list(lines), "shown": shown, "line": 1, "file": None})

    def test_a_program_is_started_called_shown_and_stopped(self):
        self.assertIsNone(self.do("start", [f"{self.python} -I server.py"]))
        self.assertIsNone(self.do("run", [f"{self.python} -I client.py 8080", f"{self.python} -I client.py 8080"], ["hello", "hello"]))
        self.assertIsNone(self.do("output", ["got /x", "got /x"]))
        self.assertIsNone(self.do("run", [f"{self.python} -I client.py 8080"], ["hello"]))
        self.assertIsNone(self.do("stop"))
        self.assertIn("does not show", self.t.unshown())                  # its last request was never shown

    def test_what_differs_and_a_command_that_fails_are_said(self):
        self.assertIn("differs", self.do("run", ["echo one"], ["two"]))
        self.assertIn("differs", self.do("run", ["echo one"]))              # nothing shown: nothing may be printed
        self.assertIn("status 3", self.do("run", ["echo gone; exit 3"]))
        self.assertIn("no such folder", self.do("run", ["cd elsewhere"]))
        self.assertIn("no program", self.do("stop"))
        with mock.patch.object(tutorial, "WAIT_S", 2):
            self.assertIn("did not listen", self.do("start", ["echo never listens"]))

    def test_a_port_that_another_process_took_is_drawn_again_and_the_rest_use_the_new_one(self):
        import socket
        with socket.socket() as taken:
            taken.bind(("127.0.0.1", self.t.port))
            taken.listen()
            before = self.t.port
            self.assertIsNone(self.do("start", [f"{self.python} -I server.py"]))
            self.assertNotEqual(self.t.port, before)
            self.assertIsNone(self.do("run", [f"{self.python} -I client.py 8080"], ["hello"]))
            self.assertIsNone(self.do("output", ["got /x"]))
            self.assertIsNone(self.do("stop"))

    def test_a_command_takes_ctrl_c_as_in_a_terminal_though_the_check_was_started_with_it_ignored(self):
        import signal
        import threading
        if threading.current_thread() is not threading.main_thread():
            self.skipTest("a signal's handling is set on the main thread")
        before = signal.signal(signal.SIGINT, signal.SIG_IGN)
        try:
            ask = "import signal; print(signal.getsignal(signal.SIGINT) is signal.SIG_IGN)"
            self.assertIsNone(self.do("run", [f"{self.python} -I -c '{ask}'"], ["False"]))
        finally:
            signal.signal(signal.SIGINT, before)

    def test_a_folder_that_the_commands_reach_is_where_the_next_ones_run(self):
        os.mkdir(os.path.join(self.folder, "notes"))
        self.assertIsNone(self.do("run", ["cd notes", "pwd"], [os.path.join(self.folder, "notes")]))


if __name__ == "__main__":
    unittest.main()
