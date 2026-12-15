"""Fresh checked runtimes sharing only parsed, immutable library declarations."""
from types import SimpleNamespace
from unittest.mock import patch
from evaluation.context import Syntax
from checker.check import check_tree
from interpreter.eval import Interpreter
from interpreter.type_facts import array_sizes
from lexer import lex
import names

SYNTAX = Syntax()
LIBRARY = names.Library(SYNTAX)


def checked_runtime(source, file):
    module = SYNTAX.parse(lex(source), 'module')
    records = check_tree(LIBRARY, module, file)
    # a warning (E-INT-004: pool work native code keeps on the scheduler's thread; X-1451) refuses nothing
    assert not [r for r in records if r.get("severity") != "warning"], records
    entry = SimpleNamespace(tree=module, key=None,
                            array_sizes=array_sizes(module, LIBRARY, file))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        return Interpreter(source, file, linked=(None, entry))
