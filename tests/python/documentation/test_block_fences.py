"""Documentation fences keep nested Fortis embedded blocks in one checked example."""
import support
import tempfile
import importlib.util
import unittest
from pathlib import Path
from unittest.mock import patch
import extract
import docset_check


class BlockFences(unittest.TestCase):
    def test_site_renderer_keeps_fenced_html_and_uses_long_closer(self):
        spec = importlib.util.spec_from_file_location('block_fence_site', support.ROOT / 'conformance/tools/site.py')
        site = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(site)
        page = site.Page('README.md', site.Linker([], None))
        source = '````fortis\n// accept\nlet fragment = ```html <!-- kept -->```\n`````\nafter'
        rendered = page.render(source)
        self.assertEqual(page.code_blocks[0][2], '// accept\nlet fragment = ```html <!-- kept -->```')
        self.assertIn('after', rendered)

    def test_four_tick_example_keeps_inner_fences_and_long_close(self):
        body = '// accept\nfunc page() {\n  let value = ```html\n  <p>Hello</p>\n  ```\n}\n'
        text = '## 3.2 Blocks\n````fortis\n' + body + '`````\n'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'doc.md').write_text(text, encoding='utf-8', newline='')
            with patch.multiple(extract, ROOT=directory, DOCS={'LR': 'doc.md'}, CORPUS=str(root / 'corpus')):
                fixtures, unmarked = extract.extract()
            self.assertEqual(unmarked, [])
            self.assertEqual(len(fixtures), 1)
            self.assertEqual(fixtures[0]['doc_line'], 3)
            self.assertEqual((root / 'corpus/LR-3.2-01.ft').read_text(encoding='utf-8'), body)
        blocks = docset_check.fences(text)
        self.assertEqual(len(blocks), 1)
        self.assertIsNone(blocks[0]['bad'])
        self.assertEqual('\n'.join(blocks[0]['lines'])+'\n', body)

    def test_non_fortis_outer_fence_is_not_an_example(self):
        text = '````text\n```fortis\n// accept\nfunc fake() {}\n```\n````\n'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'doc.md').write_text(text, encoding='utf-8', newline='')
            (root / 'corpus').mkdir()
            with patch.multiple(extract, ROOT=directory, DOCS={'LR': 'doc.md'}, CORPUS=str(root / 'corpus')):
                fixtures, unmarked = extract.extract()
            self.assertEqual((fixtures, unmarked), ([], []))

    def test_closing_line_cannot_hold_fortis_continuation(self):
        self.assertFalse(extract.closing_fence('````)', '````'))
        self.assertFalse(extract.closing_fence('```', '````'))
        self.assertTrue(extract.closing_fence('  `````  ', '````'))
