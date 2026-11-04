"""Library reference retains the checked examples beside each declaration (LR 14)."""
import support
import unittest
import libref
class AttachedExamples(unittest.TestCase):
    def test_unshipped_library_keeps_the_current_release_preview(self):
        for render in (libref.agent_page, libref.guide_page):
            self.assertIn('Preview: the remaining core runtime inventory (LR 15) arrives in v0.8.', render([]))

    def test_examples_on_both_pages(self):
        d = dict(name="answer", head="func answer() Int", declaration="func", doc="An answer.", examples='examples { test "answer" { expect answer() == 42 } }', _claims=[], _effects=[])
        model = [("text", "text helpers", "LR 6.6", [], [d])]
        for render in (libref.agent_page, libref.guide_page):
            page = render(model)
            self.assertIn(d["examples"], page)
            self.assertLess(page.index(d["head"]), page.index(d["examples"]))

    def test_member_examples_appear_once_on_each_page(self):
        member = dict(declaration="method", name="value", head="func value(self) Int", doc="", examples='examples { test "member" { expect true } }', _claims=[], _effects=[])
        owner = dict(name="Box", head="class Box", declaration="class", doc="", examples="", _claims=[], _effects=[])
        model = [("text", "text helpers", "LR 6.6", [dict(decl=owner, members=[member], variants=[])], [])]
        for render in (libref.agent_page, libref.guide_page):
            self.assertEqual(render(model).count(member["examples"]), 1)
