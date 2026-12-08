"""D-1162: the interpreter's JSON decoder reads at most `codec.MAX_NESTING` levels of arrays and objects, and a deeper
text is `codec.invalid`, not a recursion as deep as the text (a RecursionError, which dropped the connection). The
shared table tests/cases/json/nesting.json is read by fortis-vm's and fortis-native's tests/json_nesting.rs too."""
import unittest

from support import table_tests
from interpreter import codec


def text(data):
    """The row's text: its prefix, `depth` openings, its inner text, `depth` closings and its suffix."""
    return data["prefix"] + data["open"] * data["depth"] + data["inner"] + data["close"] * data["depth"] + data["suffix"]


def check(test, data, expect):
    r = codec._Reader(text(data))
    try:
        r.value()
        r.ws()
        got = {"ok": True} if r.i == len(r.s) else {"error": "codec.invalid"}
    except codec.Invalid as e:
        got = {"error": e.code}
    test.assertEqual(got, expect)


class Nesting(unittest.TestCase):
    pass


table_tests(Nesting, "json/nesting.json", check)


if __name__ == "__main__":
    unittest.main()
