"""LR 6.7: sequence tests check each result and the container left behind."""
import unittest
from support import table_tests, forall
from evaluation.context import evaluator
from interpreter.intrinsics import ASSOC, METHODS, ArrayVal, MapVal, SetVal
from interpreter.values import VOID, Failure, ListVal, ClassInfo, Instance


def normal(value):
    if value is VOID: return None
    if isinstance(value, Failure): return dict(code=value.code,payload=value.payload)
    return value


def check(test, data, expect):
    it = evaluator()
    typ, initial = data['type'], data['initial']
    if typ == 'List': value = ListVal(initial[:])
    elif typ == 'Array': value = ArrayVal(initial[:])
    elif typ == 'Deque': value = Instance(ClassInfo('Deque',{}, {}, {}),dict(front=ListVal(initial[0][:]),back=ListVal(initial[1][:])))
    else:
        value = ASSOC[typ,'default'](it,[])
        for x in initial: METHODS[typ,'set' if typ=='Map' else 'add'](it,value,x if typ=='Map' else [x])
    results=[]
    for op,*args in data['ops']:
        actual = METHODS[typ,op](it,value,args)
        if op == 'iterate':
            count = len(initial) if typ == 'List' else sum(map(len,initial))
            actual = [METHODS['ListCursor','next'](it,actual,[]) for _ in range(count+2)]
        results.append(normal(actual))
    if isinstance(value,MapVal): items=[list(x) for x in value.entries.values()]
    elif isinstance(value,SetVal): items=list(value.items.values())
    elif typ=='Deque': items=[value.fields['front'].items,value.fields['back'].items]
    else: items=value.items
    test.assertEqual(dict(results=results,items=items),expect)


class Collections(unittest.TestCase):
    @forall(lambda r: [r.randint(-4,4) for _ in range(r.randint(0,30))])
    def test_lr6_7_set_first_insertion_order(self, values):
        it=evaluator(); value=SetVal()
        for n in values: METHODS['Set','add'](it,value,[n])
        self.assertEqual(list(value.items.values()),list(dict.fromkeys(values)))
        for n in values: METHODS['Set','remove'](it,value,[n])
        self.assertEqual(METHODS['Set','count'](it,value,[]),0)

    @forall(lambda r: [r.randint(-4,4) for _ in range(r.randint(0,30))])
    def test_lr6_7_map_replacement_preserves_first_position(self, values):
        it=evaluator(); value=MapVal(); expected={}
        for i,n in enumerate(values):
            METHODS['Map','set'](it,value,[n,i]);expected[n]=i
        self.assertEqual(list(value.entries.values()),list(expected.items()))


class CountingDict(dict):
    """A dict that counts the entries walked over it, so a removal that walks the other entries shows as work (D-543)."""
    def __init__(self, *args):
        super().__init__(*args)
        self.walked = 0

    def items(self):
        self.walked += len(self)
        return super().items()

    def values(self):
        self.walked += len(self)
        return super().values()

    def keys(self):
        self.walked += len(self)
        return super().keys()

    def __iter__(self):
        self.walked += len(self)
        return super().__iter__()


class RemovalInALoop(unittest.TestCase):
    """D-543: removal is amortised O(1). 64,000 removals in a loop, the size at which removal that moved or renumbered
    the other entries was quadratic (5.65 s natively); judged by the entries walked, never by time: compaction walks the
    entries left, once for at least as many removals, so the walks stay under two per removal. The keys go in out of
    their sorted order, so the entries left are checked in first-insertion order, which a compaction that sorted them
    would break."""
    N = 64000
    INSERTION = [(i * 7919) % 64000 for i in range(64000)]      # 7919 is prime to N: every key once, not in sorted order

    def removing(self, order, typ='Map'):
        it = evaluator()
        value = ASSOC[typ, 'default'](it, [])
        store = CountingDict()
        if typ == 'Map':
            value.entries = store
        else:
            value.items = store
        for n in self.INSERTION:
            METHODS[typ, 'set' if typ == 'Map' else 'add'](it, value, [n, n] if typ == 'Map' else [n])
        for k, n in enumerate(order):
            METHODS[typ, 'remove'](it, value, [n])
            if k in (self.N // 4, self.N // 2):
                # every entry not yet removed, in first-insertion order (read past the count, which is the removals')
                gone = set(order[:k + 1])
                left = [x for x in self.INSERTION if x not in gone]
                self.assertEqual([x[0] for x in dict.values(store)] if typ == 'Map' else list(dict.values(store)), left)
        self.assertEqual(METHODS[typ, 'count'](it, value, []), 0)
        self.assertGreater(store.walked, 0)                    # compacted, and
        self.assertLess(store.walked, 2 * len(order))          # under two entries walked per removal

    def test_d543_map_oldest_first(self):
        self.removing(list(self.INSERTION))

    def test_d543_map_newest_first(self):
        self.removing(list(reversed(self.INSERTION)))

    def test_d543_map_every_other(self):
        self.removing(self.INSERTION[::2] + self.INSERTION[1::2])

    def test_d543_set_oldest_first(self):
        self.removing(list(self.INSERTION), 'Set')

    def test_d543_removed_key_comes_back_last(self):
        it = evaluator()
        value = MapVal()
        for n in range(10):
            METHODS['Map', 'set'](it, value, [n, n])
        for n in range(8):
            METHODS['Map', 'remove'](it, value, [n])             # the holes outnumber the entries: compacted
        METHODS['Map', 'set'](it, value, [3, 30])
        METHODS['Map', 'set'](it, value, [9, 90])                 # replacing keeps its place
        self.assertEqual([list(x) for x in value.entries.values()], [[8, 8], [9, 90], [3, 30]])
        self.assertEqual(value.display(), "{8: 8, 9: 90, 3: 30}")


table_tests(Collections,'collections/intrinsics.json',check)
