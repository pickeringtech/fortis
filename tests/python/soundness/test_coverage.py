"""Line counts come from instrumented executions, never from test counts."""
import unittest
import support
import coverage_report as cov


class Coverage(unittest.TestCase):
    def test_repeat_measurement_cannot_publish_stale_source_reports(self):
        import tempfile
        from pathlib import Path
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            (out / 'rust.json').write_text('old data', encoding='utf-8', newline='')
            (out / 'rust-html').mkdir()
            (out / 'rust-html/index.html').write_text('old commit', encoding='utf-8', newline='')
            (out / 'rust-target').mkdir()
            cov.clear_reports(out)
            self.assertFalse((out / 'rust.json').exists())
            self.assertFalse((out / 'rust-html').exists())
            self.assertTrue((out / 'rust-target').is_dir())

    def test_workspace_includes_query_database_outside_crates_directory(self):
        self.assertEqual(cov.workspace_crates()['compiler/query-db'], 'fortis-query-db')

    def test_terms_permit_only_exact_external_tool_spellings(self):
        import terms_check
        for name in ('LLVM_PROFILE_FILE', '-instr-profile', "record.get('profile', {})"):
            self.assertNotRegex(terms_check.external_tool_terms(name), terms_check.WORD)
        self.assertRegex(terms_check.external_tool_terms('Fortis build profiles'), terms_check.WORD)

    def test_python_zero_hit_files_remain_in_denominator(self):
        raw = {'files': {
            'checker/one.py': {'executed_lines': [1, 3], 'missing_lines': [2], 'excluded_lines': [4]},
            'checker/zero.py': {'executed_lines': [], 'missing_lines': [1, 2], 'excluded_lines': []},
            'interpreter/run.py': {'executed_lines': [1], 'missing_lines': [], 'excluded_lines': []}}}
        report = cov.python_lines(raw)
        self.assertEqual(report['checker']['covered'], 2)
        self.assertEqual(report['checker']['lines'], 5)
        self.assertEqual(report['interpreter']['covered'], 1)

    def test_llvm_segments_track_lines_and_do_not_count_gap_regions(self):
        # LLVM segments: line, column, execution count, has count, region entry, gap.
        segments = [[2, 1, 3, True, True, False], [4, 1, 0, True, True, False],
                    [5, 1, 0, False, False, False], [6, 1, 0, True, False, True],
                    [7, 1, 2, True, True, False], [7, 20, 0, False, False, False]]
        self.assertEqual(cov.segment_lines(segments), {2: 3, 3: 3, 4: 0, 7: 2})

    def test_rust_groups_by_crate_and_uses_llvm_line_totals(self):
        raw = {'data': [{'files': [
            {'filename': str(support.ROOT / 'compiler/crates/fortis-types/src/lib.rs'),
             'segments': [[1, 1, 1, True, True, False], [2, 1, 0, False, False, False]],
             'summary': {'lines': {'count': 1, 'covered': 1}}},
            {'filename': '/rustc/std/src/lib.rs', 'segments': [],
             'summary': {'lines': {'count': 90, 'covered': 80}}}]}]}
        report = cov.rust_lines(raw)
        self.assertEqual(set(report), {'fortis-types'})
        self.assertEqual(report['fortis-types']['lines'], 1)
        self.assertEqual(report['fortis-types']['covered'], 1)

    def test_html_escapes_source_and_shows_missed_lines(self):
        text = cov.source_html('x<&.py', 'if x < 2:\n  pass\n', {1: 1, 2: 0})
        self.assertIn('&lt;', text)
        self.assertNotIn('x<&.py', text)
        self.assertIn('missed', text)

    def test_missing_llvm_tools_is_explicit_not_zero_coverage(self):
        from unittest.mock import patch
        with patch.object(cov.shutil, 'which', return_value=None):
            self.assertIsNone(cov.llvm_tools('/no-such-toolchain'))
