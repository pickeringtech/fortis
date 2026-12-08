import support
import unittest
from support import table_tests
from mopup.test_checker import check

# LR 13: the frame at each exit, after the returned expression (D-1447), in a hook (D-1448), with the deferred
# blocks that run there (D-1449), and through if-expression branches and early `give`s (D-1823).
class ObservationFrames(unittest.TestCase): pass
table_tests(ObservationFrames, "effects/observation_frames.json", check)
