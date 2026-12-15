"""The end-to-end model fixture is the checked projection of the host value table."""
import importlib.util
import json
from pathlib import Path
import unittest
from support import ROOT


class ModelValues(unittest.TestCase):
    def test_generated_fixture_is_current_and_covers_column_families(self):
        path = Path(ROOT) / 'conformance/tools/data_model_values.py'
        spec = importlib.util.spec_from_file_location('data_model_values', path)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        rows = json.loads(module.TABLE.read_text(encoding='utf-8'))
        self.assertEqual(module.OUTPUT.read_text(encoding='utf-8'), module.generate(rows))
        # the same round trips on PostgreSQL, which the gate's postgres step runs (X-1407)
        self.assertEqual(module.POSTGRES_OUTPUT.read_text(encoding='utf-8'), module.generate(rows, postgres=True))
        types = {r['input']['model_type'] for r in rows if 'model_type' in r['input']}
        self.assertTrue({'Int', 'Int8', 'Int16', 'Int32', 'Int64', 'UInt8', 'UInt16', 'UInt32',
                         'UInt64', 'Float', 'Bool', 'String', 'Amount', 'Label', 'Flag', 'Measure',
                         'Int<0..>', 'String<scalars: 1..80>', 'Plan', 'Plan?', 'Int8?',
                         'Int?', 'Float?', 'Bool?', 'String?', 'Amount?', 'Int<0..>?'}.issubset(types))
        self.assertEqual({r['name'] for r in rows if 'model_type' in r['input'] and 'error' in r['expect']},
                         {'nan', 'uint64_overflow'})

    def test_data_execution_is_required_outside_g1(self):
        import sys
        sys.path.insert(0, str(Path(ROOT) / 'conformance/tools'))
        from vm_check import data_execute
        self.assertTrue(data_execute('// execute: ok\nimport fortis.data { Db }\n'))
        self.assertTrue(data_execute('// execute: ok\nimport fortis.data.sqlite { Sqlite }\n'))
        self.assertFalse(data_execute('// accept\nimport fortis.data\n'))
        self.assertFalse(data_execute('// execute: ok\nimport fortis.database\n'))
