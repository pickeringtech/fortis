"""Shared model validation rules (X-973, Platform 5.1 and 5.2)."""
import unittest
from support import table_tests
import diagnostics
from checker.models import analyse, where_calls


def check(test, data, expect):
    models, problems = analyse(data["source"])
    test.assertEqual([problem["code"] for problem in problems], expect["codes"], problems)
    for problem in problems:
        test.assertEqual(problem["fields"]["model"], "Item")
        test.assertIsInstance(problem["fields"]["entry"], str)
        test.assertIsInstance(problem["fields"]["candidates"], list)
        record = diagnostics.make(file="model.ft", **problem)
        test.assertEqual(record["class"], "Data")
        test.assertEqual(diagnostics.validate(record), [])
    if not problems:
        test.assertEqual(len(models), 1)


class ModelValidator(unittest.TestCase):
    pass


table_tests(ModelValidator, "data/validator.json", check)


def query(test, data, expect):
    models, problems = analyse(data["source"])
    test.assertEqual(problems, [])
    calls, problems = where_calls(data["source"], models)
    test.assertEqual([problem["code"] for problem in problems], expect["codes"], problems)
    for problem in problems:
        record = diagnostics.make(file="model.ft", **problem)
        test.assertEqual(record["class"], "Data")
        test.assertEqual(diagnostics.validate(record), [])
    if not problems:
        test.assertEqual(len(calls), 1)
        test.assertEqual(calls[0][0], "Item")
        test.assertEqual(list(calls[0][1]), expect["fields"])


class ModelQueries(unittest.TestCase):
    pass


table_tests(ModelQueries, "data/queries.json", query)


def elaboration(test, data, expect):
    from mopup.test_checker import LIB
    from checker.check import check_source
    records = check_source(LIB, data["source"], "model-elaboration.ft")
    test.assertEqual(sorted({record["code"] for record in records}), expect["codes"], records)
    for record in records:
        test.assertEqual(diagnostics.validate(record), [])


class ModelElaboration(unittest.TestCase):
    pass


table_tests(ModelElaboration, "data/elaboration.json", elaboration)


class ModelProvenance(unittest.TestCase):
    def test_production_projection_keeps_only_generated_permissions(self):
        from checker import models
        from checker.check import check_tree
        from mopup.test_checker import LIB
        from project import program_tree
        source = 'model Item {\n table: "items"\n key id: Int\n state: State\n}\nenum State { Open, Closed }\ntest "sample" { let x = 1 }\n'
        generated = models.elaborate(source, 'model-projection.ft')
        parsed = models.parse(generated.text)
        program_tree(parsed)
        self.assertEqual(check_tree(LIB, parsed, 'model-projection.ft'), [])

    def test_changed_tree_revokes_generated_permissions(self):
        from checker import models
        from checker.check import check_tree
        from mopup.test_checker import LIB
        source = 'model Item {\n table: "items"\n key id: Int\n}\n'
        generated = models.elaborate(source, 'model-projection.ft')
        parsed = models.parse(generated.text + '\nconst extra: Int = 1\n')
        codes = {record['code'] for record in check_tree(LIB, parsed, 'model-projection.ft')}
        self.assertIn('E-NAM-004', codes)

    def test_copied_expansion_is_authored_source_on_next_activation(self):
        from checker import models
        from checker.check import check_source
        from mopup.test_checker import LIB
        source = 'model Item {\n table: "items"\n key id: Int\n}\n'
        generated = models.elaborate(source, 'model-projection.ft')
        records = check_source(LIB, generated.text, 'model-projection.ft')
        self.assertIn('E-NAM-004', {record['code'] for record in records})
