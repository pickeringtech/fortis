"""R9: warning records are shared, opt-in and separate from typing."""
import support
import unittest
from support import table_tests
from effect_analysis.test_core import check as check_core
from checker import check as checker
from checker import api
from tree import find_all


def check(test, data, expect):
    check_core(test, data, {'codes': []})
    ty = checker.LAST_TYPER
    new = api.exported(ty)
    # The source tree is parsed separately: linting sees written local bindings, including tests.
    tree = ty.dc.lib.rec.parse(__import__('lexer').lex(data['source']), 'module')
    records = api.lints(ty, tree, data.get('strict', False), data.get('local', False))
    if 'old' in data:
        check_core(test, dict(data, source=data['old'], modules=data.get('old_modules', data.get('modules', {}))), {'codes': []})
        records += api.compare(api.exported(checker.LAST_TYPER), new, 'effects.ft')
    test.assertEqual(sorted(r['code'] + ':' + r['fields']['violating_effect'] for r in records), sorted(expect['warnings']), records)
    for record in records:
        test.assertEqual(record['severity'], 'warning')
        test.assertEqual(__import__('diagnostics').validate(record), [])


class Warnings(unittest.TestCase): pass
table_tests(Warnings, 'effects/warnings.json', check)


def check_options(test, data, expect):
    if isinstance(expect, str):
        with test.assertRaisesRegex(ValueError, expect): api.options(data)
    else:
        options, rest = api.options(data)
        test.assertEqual([options.baseline, options.strict, options.local, rest], expect)

class WarningOptions(unittest.TestCase): pass
table_tests(WarningOptions, 'effects/warning_options.json', check_options)
