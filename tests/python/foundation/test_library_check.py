"""D-1181: effect rows cover private kit intrinsics without exporting them."""
import contextlib
import io
import unittest
from unittest.mock import patch
from support import ROOT
import library_check


class PrivateIntrinsicEffects(unittest.TestCase):
    def audit(self, name):
        with patch('checker.effects.effect_data', return_value={('fortis.data', None, name): ['io', 'block']}):
            with contextlib.redirect_stdout(io.StringIO()):
                return library_check.effect_data_problems({})

    def test_private_intrinsics_have_effect_rows(self):
        for name in ('execute', 'query'):
            with self.subTest(name=name):
                self.assertEqual(self.audit(name), [])

    def test_missing_operation_is_still_rejected(self):
        self.assertIn('names no operation', self.audit('missingOperation')[0])

    def test_public_signature_inventory_stays_public(self):
        public = library_check.signatures(str(ROOT / 'reference/library/kits/fortis.data.ft'))
        self.assertIn('Database.connect', public)
        self.assertNotIn('execute', public)
        self.assertNotIn('query', public)


class EveryTrustedOperationHasItsRow(unittest.TestCase):
    """D-3140: a caller reads a trusted operation's effects from its row alone, so the audit refuses a trusted operation
    of a core or kit module without one (an operation with none has an empty row and its `why`), and one whose row
    leaves `alloc` out though it returns a new heap value: text, a collection, a class holding one, a kit's opaque
    handle."""

    def audit(self, data, kits=library_check.KITS):
        with contextlib.redirect_stdout(io.StringIO()):
            return library_check.allocation_problems({}, kits=kits, data=data)

    def shipped(self):
        from checker.effects import effect_data
        return dict(effect_data())

    def test_the_shipped_rows_pass(self):
        self.assertEqual(self.audit(self.shipped()), [])

    def test_a_removed_row_fails(self):
        # the review's programs (P0-6): each operation's row removed in turn is named
        for key in (('fortis.data.postgres', 'Postgres', 'open'), ('fortis.runtime', 'Tls', 'load'),
                    ('fortis.http.server', 'Logger', 'info'), ('fortis.jobs', 'Queue', 'enqueue'),
                    ('fortis.security', 'Tokens', 'checkKey'), ('fortis.numeric.math', None, 'sin'),
                    ('fortis.http.server', None, 'health')):
            with self.subTest(key=key):
                data = self.shipped()
                del data[key]
                problems = self.audit(data)
                self.assertEqual(len(problems), 1, problems)
                self.assertIn(f"{key[0]} {(key[1] + '.') if key[1] else ''}{key[2]} is trusted and has no effect row", problems[0])

    def test_a_heap_result_without_alloc_fails(self):
        # a new string, a collection of kit values, a kit's opaque handle and a class holding strings
        for key, result in ((('fortis.http.server', 'CsrfToken', 'markup'), 'String'),
                            (('fortis.runtime', 'RunningServer', 'runJobs'), 'List[JobRun]'),
                            (('fortis.runtime', 'RunningServer', 'client'), 'Client'),
                            (('fortis.runtime', 'Tls', 'load'), 'Tls'),
                            (('fortis.http.server', 'PublicProblem', 'from'), 'PublicProblem')):
            with self.subTest(key=key):
                data = self.shipped()
                data[key] = tuple(e for e in data[key] if e != 'alloc')
                problems = self.audit(data)
                self.assertEqual(problems, [f"allocation: {key[0]} {key[1]}.{key[2]} returns a new {result}, but its effect facts do not say `alloc` (D-2880)"])

    def test_a_new_kit_cannot_default_to_pure_noalloc(self):
        import os
        import tempfile
        with tempfile.TemporaryDirectory() as kits:
            for f in os.listdir(library_check.KITS):
                with open(os.path.join(library_check.KITS, f), encoding='utf-8', newline='') as source, open(os.path.join(kits, f), 'w', encoding='utf-8', newline='') as copy:
                    copy.write(source.read())
            with open(os.path.join(kits, 'fortis.acme.ft'), 'w', encoding='utf-8', newline='') as kit:
                kit.write('export class Widget {\n  handle: Void\n  export trusted pure func make() Widget\n'
                          '  export trusted func poke(self)\n}\n')
            data = self.shipped()
            self.assertEqual(sorted(p.split(' is trusted')[0] for p in self.audit(data, kits)),
                             ['effects: fortis.acme Widget.make', 'effects: fortis.acme Widget.poke'])
            data[('fortis.acme', 'Widget', 'make')] = ()
            data[('fortis.acme', 'Widget', 'poke')] = ()
            self.assertEqual(self.audit(data, kits), ['allocation: fortis.acme Widget.make returns a new Widget, but its effect facts do not say `alloc` (D-2880)'])
            data[('fortis.acme', 'Widget', 'make')] = ('alloc',)
            self.assertEqual(self.audit(data, kits), [])

    def test_a_contract_before_trusted_is_a_signature(self):
        rows = library_check.signatures(str(ROOT / 'reference/library/kits/fortis.http.server.ft'))
        for name in ('health', 'ready', 'metrics'):
            self.assertTrue(rows[name]['trusted'], name)


class EffectRows(unittest.TestCase):
    """D-3140: a row may list no effect only with its reason (checker/effects.py `load_effect_data`, as fortis-types'
    `load_effect_data`)."""

    def load(self, row):
        import json
        import os
        import tempfile
        from checker.effects import load_effect_data
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, 'fortis.json'), 'w', encoding='utf-8', newline='') as f:
                json.dump({'schema': 'fortis.effects/v1', 'package': 'fortis', 'operations': [row]}, f)
            return load_effect_data(d, ['fortis'])

    def test_an_empty_row_needs_its_why(self):
        base = {'module': 'fortis.host', 'owner': 'Clock', 'name': 'now'}
        self.assertEqual(self.load(dict(base, effects=[], why='reads a register')), {('fortis.host', 'Clock', 'now'): ()})
        for bad in (dict(base, effects=[]), dict(base, effects=[], why=' '), dict(base, effects='alloc'),
                    dict(base, effects=['fail'], why='x'), dict(base, effects=['alloc', 'alloc'], why='x')):
            with self.subTest(row=bad), self.assertRaises(ValueError):
                self.load(bad)
