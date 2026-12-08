"""PROG-DIA-07, LR 10.3 and 13 (D-1915, D-1917; X-1227, X-1228): every runtime record's text, one row per kind, over
the table fortis_vm::render shares (tests/cases/runtime/record_text.json). The interpreter holds a record's named
fields in their text order (a failure's payload as its error declares them, a log's and an observation's fields as
written); a row's `order` stands for that, and the JSON record sorts them. Every text a program supplies is escaped."""
import json
import unittest
from support import forall, table_tests
from interpreter import records


def held(record, order):
    """The record as the interpreter holds it: its named fields in their text order."""
    if order is None:
        return record
    record = dict(record)
    for key in ("payload", "fields"):
        if isinstance(record.get(key), dict):
            fields = record[key]
            record[key] = {k: fields[k] for k in order if k in fields} | {k: v for k, v in fields.items() if k not in order}
    return record


def check(test, data, expect):
    test.assertEqual(records.render(held(data["record"], data.get("order"))), expect)


class RecordText(unittest.TestCase):
    @forall(lambda rng: "".join(chr(rng.choice([rng.randrange(0, 0x20), 0x7f, rng.randrange(0x80, 0xa0), rng.randrange(0x20, 0x7f),
                                                0x2028, 0x2029, rng.randrange(0xa0, 0x3000)]))
                                for _ in range(rng.randrange(0, 12))))
    def test_no_program_text_breaks_a_record_line(self, text):
        # whatever a program puts in a test's name and evidence, an observation's field, a log's request or a failure's
        # code, the text is one line per record line, with no control character or line separator left (D-1917; X-1295,
        # D-1961, D-1962): `str.splitlines` finds no break the record did not write
        rendered = [
            records.render({"kind": "test-result", "test": text, "case": text, "status": "fail",
                            "evidence": {"actual": text, "expected": text, "line": 1}, "rule": "LANG-14-02"}),
            records.render({"kind": "observation-event", "schema": "S", "fields": {"f": text}, "rule": "LANG-13-01"}),
            records.render({"kind": "observation-frame", "schema": "S", "function": "f", "fields": {"f": text}, "outcome": "success",
                            "truncated": [], "start": 0, "duration": 0, "rule": "LANG-13-02"}),
            records.render({"kind": "log", "level": "info", "message": text, "function": "f", "fields": {"f": text},
                            "request": text, "route": text, "rule": "LANG-13-04"}),
            records.render({"kind": "access", "request": text, "method": "GET", "route": text, "status": 200, "duration": "1",
                            "failure": text, "rule": "PLAT-04-06"}),
            records.render({"kind": "runtime-failure", "code": text, "message": text, "payload": {"f": text}, "cause": [],
                            "origin": {"file": text, "function": "f", "line": 1, "module": "m"}, "annotations": [],
                            "reported_by": "main", "rule": "LANG-10-07"}),
        ]
        for line in rendered:
            self.assertFalse(any(records._control(c) for c in line), (text, line))
            self.assertEqual(line.splitlines(), [line], (text, line))

    def test_the_json_record_is_one_line_of_ascii(self):
        # every runtime record's JSON line (X-1295): what the interpreter writes is the bytes the VM and native write,
        # and a line or paragraph separator, a C1 control or any other character is a `\u` escape
        for c in ("\u2028", "\u2029", "\x85", "\x1b", "\xe9", "\U0001F600"):
            line = json.dumps({"kind": "log", "message": f"a{c}b"}, sort_keys=True)
            self.assertTrue(line.isascii(), line)
            self.assertEqual(line.splitlines(), [line])

    def test_a_property_input_is_written_in_its_parameters_order(self):
        # D-1960: the record's JSON sorts an input's keys; its text lists them as the property declares them
        domain = {"kind": "record", "fields": [["zeta", {"kind": "int"}], ["alpha", {"kind": "int"}]]}
        self.assertEqual(records.input_text(domain, {"alpha": 1, "zeta": 2}), '{"zeta": 2, "alpha": 1}')
        # a key the domain does not name follows, sorted; no domain keeps the sorted order
        self.assertEqual(records.input_text(domain, {"b": 0, "a": 0, "alpha": 1}), '{"alpha": 1, "a": 0, "b": 0}')
        self.assertEqual(records.input_text({}, {"b": 1, "a": "\u2028"}), '{"a": "\\u2028", "b": 1}')


table_tests(RecordText, "runtime/record_text.json", check)


class RecordJson(unittest.TestCase):
    """X-1295: the interpreter's JSON line of a runtime record, which fortis_runtime::records::json_line writes for the
    VM and native code; tests/cases/runtime/record_json.json is shared with fortis-runtime's tests."""


table_tests(RecordJson, "runtime/record_json.json", lambda t, r, e: t.assertEqual(json.dumps(r, sort_keys=True), e))


if __name__ == "__main__":
    unittest.main()
