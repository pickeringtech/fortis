"""LR 11.8 (D-2368): a hook reaches its target through `needs` and `self` only, and every other name it writes is its
aspect module's, a constant that shares a target parameter's name included. The shared table
`tests/cases/effects/aspect_hook_names.json` is read by compiler/crates/fortis-types/tests/aspect_hook_names.rs too."""
import unittest
from support import table_tests
from mopup.test_checker import check


class HookNames(unittest.TestCase):
    pass


table_tests(HookNames, "effects/aspect_hook_names.json", check)
