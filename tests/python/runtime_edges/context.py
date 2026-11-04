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
    assert not records, records
    entry = SimpleNamespace(tree=module, key=None,
                            array_sizes=array_sizes(module, LIBRARY, file))
    with patch('interpreter.eval.fparser.load_grammar', return_value=SYNTAX):
        return Interpreter(source, file, linked=(None, entry))
