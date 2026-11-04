"""v0.2 rc.3 carried runtime defects (D-980 to D-984): the definitional interpreter runs each shared program, behind
the reference checker, with the console lines and the trace the VM and native code give too (LR 7.9)."""
import unittest
from support import table_tests
from runtime_edges.test_v020_feat_k2 import run


def check(test, data, expect):
    runtime = run(data['source'])
    test.assertEqual(runtime.run_main([]), 0)
    test.assertEqual(runtime.out, expect['out'])
    test.assertEqual(runtime.trace, expect['trace'])


class V020Rc3F2(unittest.TestCase):
    pass


table_tests(V020Rc3F2, "runtime/v020_rc3_f2.json", check)

if __name__ == '__main__':
    unittest.main()
