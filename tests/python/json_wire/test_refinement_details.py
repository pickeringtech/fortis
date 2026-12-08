"""Complete refinement details shared with the VM and native codecs; no stored value leaks."""
import json
import unittest
from support import table_tests
from interpreter import codec
from interpreter.values import ListVal


def check(test, row, expected):
    kind, value, lo, hi = (row[k] for k in ('kind', 'value', 'lo', 'hi'))
    if kind == 'int':
        desc = ('int', -(1 << 63), (1 << 63)-1, lo, hi)
    elif kind == 'string':
        desc = ('string', lo, hi)
    else:
        value = ListVal([0] * value)
        desc = ('sized', ('list', ('int', -(1 << 63), (1 << 63)-1)), lo, hi)
    text = codec.to_text(value)
    encoded = codec.to_bytes(value, None)
    for call in (lambda: codec.from_text(desc, text, None),
                 lambda: codec.from_text(desc, text, None, wire=True),
                 lambda: codec.from_bytes(desc, encoded, None)):
        with test.assertRaises(codec.Invalid) as caught: call()
        test.assertEqual((caught.exception.code, caught.exception.detail), ('refinement.out_of_range', expected))


class RefinementDetails(unittest.TestCase):
    pass


table_tests(RefinementDetails, 'codec/refinement_details.json', check)
