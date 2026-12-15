"""Fixed collection storage and operations (LR 6.7, X-1176, X-1177)."""
from dataclasses import dataclass
from interpreter.values import ListVal, VOID, optional_present, deep_copy, FortisError
from interpreter.values import MapVal, Failure

def fail(code, **payload): return Failure(code, payload)

@dataclass
class FixedListVal(ListVal):
    capacity: int = 0

@dataclass
class FixedMapVal(MapVal):
    capacity: int = 0

def create(it, p, n, map=False):
    if n is None or n < 0: raise FortisError('fixed collection needs a non-negative capacity')
    return FixedMapVal(capacity=n) if map else FixedListVal([], n)

def push(it, v, p):
    if len(v.items) == v.capacity: return fail('collection.full')
    v.items.append(p[0]); return VOID

def set_item(it, v, p):
    i, x = p
    if not 0 <= i < len(v.items): return fail('collection.index', index=i)
    it.destroy(v.items[i]); v.items[i] = x; return VOID

def slot(it, v, key):
    return next((i for i, (k, _) in v.entries.items() if it.equal(k, key)), None)

def map_get(it, v, p):
    i = slot(it, v, p[0]); return None if i is None else optional_present(v.entries[i][1])

def map_set(it, v, p):
    k, x = p; i = slot(it, v, k)
    if i is not None:
        old_k, old_v = v.entries[i]; it.destroy(old_v); it.destroy(k)
        v.entries[i] = (old_k, x)
    else:
        if len(v.entries) == v.capacity: return fail('collection.full')
        v.entries[v.custom_seq] = (k, x); v.custom_seq += 1
    return VOID

def map_remove(it, v, p):
    i = slot(it, v, p[0])
    if i is None: return None
    k, x = v.entries.pop(i); it.destroy(k); return optional_present(x)

def register(assoc, methods):
    assoc[('FixedList', 'default')] = lambda it,p: create(it,p,None)
    assoc[('FixedMap', 'default')] = lambda it,p: create(it,p,None,True)
    for name in ('count', 'get', 'pop'):
        methods[('FixedList', name)] = methods[('List', name)]
    # `FixedList.at` lends the element (`alias T from self`), so it hands back the element itself, never `List.at`'s
    # copy (D-2980 made that one copy; D-3060)
    methods[('FixedList', 'at')] = lambda it,v,p: v.items[p[0]] if 0 <= p[0] < len(v.items) else fail('collection.index', index=p[0])
    methods[('FixedList', 'set')] = set_item
    methods[('FixedList', 'push')] = push
    methods[('FixedList', 'asView')] = lambda it,v,p: v
    methods[('FixedMap', 'get')] = map_get
    methods[('FixedMap', 'set')] = map_set
    methods[('FixedMap', 'remove')] = map_remove
    methods[('FixedMap', 'count')] = lambda it,v,p: len(v.entries)
    methods[('FixedMap', 'containsKey')] = lambda it,v,p: slot(it,v,p[0]) is not None
    methods[('FixedMap', 'keys')] = lambda it,v,p: FixedListVal([deep_copy(k) for k,x in v.entries.values()], v.capacity)
    methods[('FixedMap', 'values')] = lambda it,v,p: FixedListVal([deep_copy(x) for k,x in v.entries.values()], v.capacity)
