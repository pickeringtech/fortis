"""Platform 4.1 (D-2326): a `model` is never a request parameter (`E-HTTP-002`), from the shared table
`tests/cases/http/model_params.json` that compiler/crates/fortis-types/tests/http_model_params.rs reads too."""
import unittest
from support import table_tests
from mopup.test_checker import check


class ModelParams(unittest.TestCase):
    pass


table_tests(ModelParams, "http/model_params.json", check)
