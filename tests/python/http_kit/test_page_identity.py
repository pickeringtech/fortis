"""D-1265: response classification retains the checker's nominal result identity."""
import unittest
from interpreter.eval import Interpreter
from interpreter.type_facts import optional_site


class PageIdentity(unittest.TestCase):
    def test_functions_and_methods_use_the_checked_result(self):
        for imports, result, expression, expected in [
            ('import fortis.web.ssr { Page }', 'Page', 'Page.redirect("/")', True),
            ('import fortis.web.ssr as web', 'web.Page', 'web.Page.redirect("/")', True),
            ('import fortis.web.ssr', 'ssr.Html[ssr.Flow]', '```html <p>OK</p>```', True),
            ('import fortis.web.ssr { Html, Body }', 'Html[Body]', '```html <form></form>```', True),
            ('class Page derive Codec {}', 'Page', 'Page()', False),
        ]:
            with self.subTest(result=result, imports=imports):
                src = f'''{imports}
func endpoint() {result} => {expression}
class State {{
  export func endpoint(self) {result} => {expression}
}}
'''
                it = Interpreter(src, 'page_identity.ft')
                heads = [it.funcs['endpoint'][0], it.classes['State'].methods['endpoint'][0]]
                for head in heads:
                    self.assertEqual(optional_site(it.file, head) in it.page_endpoints, expected)

    def test_linked_modules_keep_page_facts_at_the_declaring_file(self):
        from pathlib import Path
        import tempfile
        from unittest.mock import patch
        from runtime_edges.context import SYNTAX
        from checker import check
        from interpreter.link import link
        from interpreter.http_host import ProgramHost
        import resolve
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'src').mkdir()
            (root / 'project.yaml').write_text('schema: fortis.project/v1\nname: pages\nversion: 0.1.0\nentry: main\nexports: []\ndependencies:\n  fortis: "1.0"\n', encoding='utf-8', newline='')
            (root / 'src/main.ft').write_text('''import pages.routes as routes
import fortis.host { Network }
import fortis.http.server { PublicApi, get }
class Page derive Codec {}
@get("/json")
PublicApi func json() Page => Page()
application App {
  state: routes.State
  routes: [routes.page, routes.State.page, json]
}
try func main(network: Network) {
  App.run(network, state: routes.State()) or fail
}
''', encoding='utf-8', newline='')
            (root / 'src/routes.ft').write_text('''import fortis.web.ssr as web
import fortis.http.server { PublicApi, get }
@get("/page")
export PublicApi func page() web.Page => web.Page.redirect("/")
export class State {
  @get("/method")
  export PublicApi func page(self) web.Html[web.Flow] => ```html <p>OK</p>```
}
''', encoding='utf-8', newline='')
            ps = resolve.PackageSet(str(root), str(root.parent), SYNTAX)
            self.assertEqual([r for r in ps.run() if r.get('code')], [])
            self.assertEqual(check.check_package_set(ps), [])
            linked, entry = link(ps, SYNTAX, 'main')
            with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
                it = Interpreter('', entry.file, linked=(linked, entry))
                for module in linked.modules.values():
                    if module is not entry:
                        it.load_module(module.tree, module.file, module.key)
            host = ProgramHost(it)
            self.assertEqual([host.page(i) for i in range(3)], [True, True, False])
            self.assertEqual([host.page_endpoint(i) for i in range(3)], [True, True, False])
