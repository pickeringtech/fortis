import support
import unittest
from vm_check import audits, audit_execute

class AuditComparison(unittest.TestCase):
    def test_keys_are_local_but_contents_and_repeated_fingerprints_agree(self):
        def row(key, line=7):
            return dict(kind='audit', event='secret.reveal', secret=f'Secret({key})', at=f'a.ft:{line}')
        self.assertEqual(audits([row('00000001'), row('00000001')]), audits([row('11111111'), row('11111111')]))
        self.assertNotEqual(audits([row('00000001'), row('00000001')]), audits([row('11111111'), row('22222222')]))
        self.assertNotEqual(audits([row('00000001')]), audits([row('11111111', 8)]))
        self.assertNotEqual(audits([row('00000001')]), audits([row('plaintext')]))
        self.assertEqual(audits([dict(kind='log')]), [])

    def test_host_audit_fixtures_are_required_outside_g1(self):
        self.assertTrue(audit_execute('// execute: true\n// audit-records: exact\n'))
        self.assertFalse(audit_execute('// accept\n// audit-records: exact\n'))
        self.assertFalse(audit_execute('// execute: true\n'))


class PackageAuditComparison(unittest.TestCase):
    def test_package_audits_compare_json_and_vm_records(self):
        from packages_check import package_audits
        row = dict(kind='audit', event='secret.reveal', secret='Secret(01234567)', at='src/bbb.ft:7')
        import json
        expected = audits([row])
        for text in [json.dumps(row), 'record: ' + json.dumps(row),
                     'record: kind=audit; event=secret.reveal; secret=Secret(01234567); at=src/bbb.ft:7']:
            self.assertEqual(package_audits(text), expected)
        self.assertEqual(package_audits('done\nrecord: {bad json}\nrecord: kind=log'), [])

    def test_package_runfile_checks_each_backends_audit_location(self):
        import json
        from subprocess import CompletedProcess
        from unittest.mock import patch
        from packages_check import judge_runfile
        row = dict(kind='audit', event='secret.reveal', secret='Secret(01234567)', at='src/bbb.ft:7')
        for wrong_vm in [False, True]:
            def run(args, **kwargs):
                if 'vm' in args:
                    site = 'src/aaa.ft:7' if wrong_vm else row['at']
                    text = 'observed: done\nrecord: kind=audit; event=secret.reveal; secret=Secret(01234567); at=' + site
                    return CompletedProcess(args, 0, text, '')
                if 'native' in args:
                    return CompletedProcess(args, 0, 'observed: done\nrecord: ' + json.dumps(row), '')
                if 'build' in args:
                    return CompletedProcess(args, 0, '', '')
                return CompletedProcess(args, 0, 'done\n', json.dumps(row))
            with patch('packages_check.subprocess.run', side_effect=run), \
                    patch('packages_check.os.path.exists', return_value=True), \
                    patch('packages_check.os.path.lexists', return_value=False):
                problems = judge_runfile('audit-unit', '/fixture', dict(verdict='execute', expected='done',
                    runfile='src/app.ft', audit_at=['src/bbb.ft:7']))
            self.assertEqual(bool(problems), wrong_vm, problems)
            if wrong_vm:
                self.assertTrue(all('audit records vm ' in problem for problem in problems), problems)
