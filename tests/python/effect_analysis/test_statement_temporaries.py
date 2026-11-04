"""R28, X-862: every value a statement makes and does not hand to an owner is a statement temporary, destroyed at the
statement's end and at every exit that leaves it: its drop is charged (11.3) and a linear one unconsumed there is lost
(E-OBL-001, E-OBL-005; 10.1). The table walks every expression form with a fresh cleanup value and a fresh linear value
in operand position (D-954, D-955, D-956, D-957)."""
import unittest
from support import table_tests
from effect_analysis.test_core import check
class StatementTemporaries(unittest.TestCase):
    pass
table_tests(StatementTemporaries, "effects/statement_temporaries.json", check)
