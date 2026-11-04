import unittest
from support import table_tests
from effect_analysis.test_core import check
class Cases(unittest.TestCase):
    pass
table_tests(Cases, "effects/intrinsic_transfers.json", check)


def graph(test, data, expect):
    from checker import check as checker
    from mopup.test_checker import LIB
    declarations = []
    for index, targets in enumerate(data['edges']):
        fields = ['value: Decimal'] if data['decimal'][index] else []
        fields += [f'next{j}: List[Node{target}]' for j, target in enumerate(targets)]
        declarations.append(f'class Node{index} derive Equatable {{' + '\n'.join(fields) + '}')
    probes = '\n'.join(f'func probe{i}(a: Node{i}, b: Node{i}) Bool => a == b' for i in range(len(declarations)))
    for order in data['orders']:
        source = '\n'.join(declarations[i] for i in order) + '\n' + probes
        records = checker.check_source(LIB, source, 'graph.ft')
        test.assertEqual(records, [], (data['seed'], order, records))
        for index, allocates in enumerate(expect):
            test.assertEqual(set(checker.LAST_TYPER.summaries[f'function probe{index}'].effects), {'alloc'} if allocates else set(), (data['seed'], order, index))

class GeneratedGraphs(unittest.TestCase):
    pass
table_tests(GeneratedGraphs, "effects/intrinsic_transfer_graphs.json", graph)
