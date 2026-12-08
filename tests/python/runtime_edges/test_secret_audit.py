import support
import unittest
from types import SimpleNamespace
from interpreter import intrinsics, records
from interpreter.eval import Interpreter
from unittest.mock import patch

class Reveal(unittest.TestCase):
    def test_reveal_records_fingerprint_before_returning_a_copy(self):
        seen = []
        it = SimpleNamespace(file="audit.ft", intrinsic_at="audit.ft:12", emit=lambda r: seen.append(records.validate(r)))
        secret = intrinsics.SecretVal("never in records")
        self.assertEqual(intrinsics.reveal(it, [secret]), "never in records")
        self.assertEqual(seen, [dict(kind="audit", event="secret.reveal", secret=secret.display(), at="audit.ft:12")])
        self.assertNotIn("never in records", str(seen))
        self.assertIn("audit.ft:12", records.render(seen[0]))

    def test_call_sites_survive_argument_evaluation_and_module_alias(self):
        source = '''import fortis.host { Host, reveal, Secret, SecretAccess }
import fortis.host as host
func main() {
 let caps = Host.capabilities()
 match caps.environment.get("K_TEST_SECRET") {
 present(s) => {
  discard reveal(s, cap: caps.secretAccess)
  discard host.reveal(s, cap: caps.secretAccess)
  let extract: fn(Secret[String], SecretAccess) String = reveal
  discard extract(s, caps.secretAccess)
 }
 null => {}
 }
}
'''
        with patch.dict("os.environ", {"K_TEST_SECRET": "never in records"}):
            it = Interpreter(source, "audit.ft")
            self.assertEqual(it.run_main([]), 0)
        audit = [r for r in it.reports if r['kind'] == 'audit']
        self.assertEqual([r['at'] for r in audit], ['audit.ft:7', 'audit.ft:8', 'audit.ft:10'])
        self.assertEqual(audit[0]['secret'], audit[1]['secret'])
        self.assertEqual(it.out, [])

    def test_imported_method_hook_records_its_declaration_file(self):
        from support import ROOT
        from runtime_edges.context import SYNTAX
        from checker import check
        from interpreter.link import link
        import resolve
        package = ROOT / 'conformance/packages/exec.aspect.methods'
        ps = resolve.PackageSet(str(package), str(package.parent), SYNTAX)
        self.assertEqual([r for r in ps.run() if r.get('code')], [])
        self.assertEqual(check.check_package_set(ps), [])
        linked, entry = link(ps, SYNTAX, 'app')
        runtime = Interpreter('', 'src/app.ft', linked=(linked, entry))
        for other in linked.modules.values():
            if other is not entry:
                runtime.load_module(other.tree, 'src/notes.ft', other.key)
        self.assertEqual(runtime.run_main([]), 0)
        audits = [r for r in runtime.reports if r['kind'] == 'audit']
        self.assertEqual(len(audits), 1)
        self.assertEqual(audits[0]['at'], 'src/notes.ft:7')


    def test_repeated_declaration_names_and_closures_keep_module_files(self):
        import json
        from support import ROOT
        from runtime_edges.context import SYNTAX
        from checker import check
        from interpreter.link import link
        import resolve
        package = ROOT / 'conformance/packages/exec.reveal.locations'
        ps = resolve.PackageSet(str(package), str(package.parent), SYNTAX)
        self.assertEqual([r for r in ps.run() if r.get('code')], [])
        self.assertEqual(check.check_package_set(ps), [])
        linked, entry = link(ps, SYNTAX, 'app')
        runtime = Interpreter('', 'src/app.ft', linked=(linked, entry))
        for other in linked.modules.values():
            if other is not entry:
                name = other.key.rsplit('.', 1)[-1]
                runtime.load_module(other.tree, f'src/{name}.ft', other.key)
        self.assertEqual(runtime.run_main([]), 0)
        audits = [r for r in runtime.reports if r['kind'] == 'audit']
        expected = json.loads((package / 'expect.json').read_text(encoding='utf-8'))['audit_at']
        self.assertEqual([r['at'] for r in audits], expected)
