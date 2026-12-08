"""lsp_check.py's own helpers (v0.9 R9, R13): positions, edits, framing, and what the server shows for several checks
with modules open (D-1742)."""
import collections
import json
import unittest

import support  # noqa: F401  (makes conformance/tools importable)
import lsp_check


class Positions(unittest.TestCase):
    TEXT = 'let a = "é\U0001F600" + b\nnext'

    def test_utf16_offsets_count_a_surrogate_pair_as_two(self):
        line = self.TEXT.split("\n")[0]
        self.assertEqual(lsp_check.char_index(line, 15), 14)
        self.assertEqual(lsp_check.char_index(line, 11), 10)
        # inside the pair is the character's start; past the end is the end
        self.assertEqual(lsp_check.char_index(line, 12), 11)
        self.assertEqual(lsp_check.char_index(line, 99), len(line))

    def test_an_lsp_position_is_a_character_offset(self):
        self.assertEqual(lsp_check.lsp_offset(self.TEXT, {"line": 1, "character": 2}), self.TEXT.index("next") + 2)
        self.assertEqual(lsp_check.lsp_offset(self.TEXT, {"line": 9, "character": 0}), len(self.TEXT))


class Edits(unittest.TestCase):
    def test_lsp_and_record_edits_agree(self):
        text = 'test "x" {\n  let b = "\U0001F600" + a\n}\n'
        record = [{"file": "f", "line": 2, "column": 17, "end_line": 2, "end_column": 17, "replacement": "copy "}]
        lsp = [{"range": {"start": {"line": 1, "character": 17}, "end": {"line": 1, "character": 17}}, "newText": "copy "}]
        want = 'test "x" {\n  let b = "\U0001F600" + copy a\n}\n'
        self.assertEqual(lsp_check.apply_record_edits(text, record), want)
        self.assertEqual(lsp_check.apply_lsp_edits(text, lsp), want)

    def test_edits_apply_from_the_end(self):
        text = "ab\ncd\n"
        edits = [{"line": 1, "column": 1, "end_line": 1, "end_column": 2, "replacement": "X"},
                 {"line": 2, "column": 2, "end_line": 3, "end_column": 1, "replacement": "Y"}]
        self.assertEqual(lsp_check.apply_record_edits(text, edits), "Xb\ncY")


class Framing(unittest.TestCase):
    def test_a_frame_round_trips_and_waits_for_its_body(self):
        message = {"jsonrpc": "2.0", "id": 1, "result": {"text": "café"}}
        data = lsp_check.frame(message) + lsp_check.frame({"id": 2})
        got, rest = lsp_check.parse_frame(bytearray(data))
        self.assertEqual(got, message)
        self.assertEqual(lsp_check.parse_frame(rest)[0], {"id": 2})
        partial = bytearray(lsp_check.frame(message)[:-3])
        self.assertEqual(lsp_check.parse_frame(partial), (None, partial))

    def test_a_frame_without_a_length_is_a_failure(self):
        with self.assertRaises(lsp_check.Failure):
            lsp_check.parse_frame(bytearray(b"Content-Type: x\r\n\r\n{}"))


def r(line, file="/a/m.ft", code="E-NAM-001"):
    return {"code": code, "file": file, "line": line}


def lines(*records):
    return collections.Counter(json.dumps(x, sort_keys=True) for x in records)


class Merge(unittest.TestCase):
    def test_a_record_an_earlier_check_gave_for_a_file_is_not_given_again(self):
        got = lsp_check.merged_shown(lsp_check.shown_for([r(1), r(1), r(2)], {}), lsp_check.shown_for([r(2), r(3), r(1, "/a/other.ft")], {}))
        self.assertEqual(got, lines(r(1), r(1), r(2), r(3), r(1, "/a/other.ft")))

    def test_an_open_module_shows_its_own_check(self):
        # D-1742: the package check's records for the open module give way to the module check's; a record that
        # names the manifest and the package check gives is shown once; a fallback's is shown on the module
        manifest = r(1, "/a/project.yaml", "E-NAM-011")
        package = [r(1, "/a/lib.ft", "E-SYN-000"), manifest]
        fallback = r(1, "/a/project.yaml")
        view = lsp_check.shown_for(package, {"/a/m.ft": [fallback, manifest]})
        self.assertEqual(view["/a/m.ft"], [json.dumps(fallback, sort_keys=True)])
        self.assertEqual(lsp_check.merged_shown(view), lines(r(1, "/a/lib.ft", "E-SYN-000"), manifest, fallback))
        # a type-checked module: its records replace the package check's for it
        view = lsp_check.shown_for([r(1), r(2, "/a/lib.ft")], {"/a/m.ft": [r(4), r(5)]})
        self.assertEqual(lsp_check.merged_shown(view), lines(r(4), r(5), r(2, "/a/lib.ft")))

    def test_a_record_path_is_relative_to_the_repository_or_absolute(self):
        self.assertEqual(lsp_check.record_path("/x/y.ft"), "/x/y.ft")
        self.assertTrue(lsp_check.record_path("examples/01_hello.ft").endswith("/examples/01_hello.ft"))


class Outline(unittest.TestCase):
    def test_members_carry_their_owner(self):
        symbols = [{"name": "Cart", "selectionRange": {"start": {"line": 1, "character": 13}}, "children": [
            {"name": "count", "selectionRange": {"start": {"line": 4, "character": 19}}, "children": []}]}]
        self.assertEqual(lsp_check.outline_of(symbols), [("Cart", 2, 13, None), ("count", 5, 19, "Cart")])


if __name__ == "__main__":
    unittest.main()
