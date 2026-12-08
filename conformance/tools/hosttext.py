"""How the reference toolchain and the gate's tools write text, the same on every host (D-2202).

Every text they write is UTF-8 with `\\n` line ends, as fortisc writes it. Python's own defaults differ by host: on
Windows a standard stream that is a pipe or a file takes the ANSI code page (cp1252), because every tool runs as
`python -I`, which ignores PYTHONUTF8 and PYTHONIOENCODING, so a character outside that code page stops the program
with UnicodeEncodeError and one inside it reaches the reader as a byte that is not UTF-8; and its standard output and
error turn each `\\n` into `\\r\\n`. A command's entry point calls `utf8_stdio()` before it writes anything.

Every function takes the streams (the `sys` ones when omitted), so its answers are unit-tested on any host
(tests/python/foundation/test_host_text.py).
"""
import sys


def utf8_stdio(streams=None):
    """Make each standard stream write UTF-8 with `\\n` line ends, keeping its error handler (standard error's
    `backslashreplace`). A stream that is not a text file of the io module (a test's StringIO, or None when there is
    no console) is left as it is."""
    for stream in (sys.stdout, sys.stderr) if streams is None else streams:
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            reconfigure(encoding="utf-8", errors=stream.errors, newline="\n")
