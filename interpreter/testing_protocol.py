"""Version 1 of reference/testing-protocol.md. Wire values, never runtime objects."""
from copy import deepcopy

VERSION = 1
MASK = (1 << 64) - 1
POOL = 'abcxyz '


class Rng:
    def __init__(self, seed):
        self.state = seed & MASK

    def next(self):
        self.state = (self.state + 0x9e3779b97f4a7c15) & MASK
        z = self.state
        z = ((z ^ (z >> 30)) * 0xbf58476d1ce4e5b9) & MASK
        z = ((z ^ (z >> 27)) * 0x94d049bb133111eb) & MASK
        return z ^ (z >> 31)

    def between(self, lo, hi):
        return lo + self.next() % (hi - lo + 1)


def fnv(text):
    h = 0xcbf29ce484222325
    for b in text.encode('utf-8'):
        h = ((h ^ b) * 0x100000001b3) & MASK
    return h


def case_seed(seed, index):
    return fnv(f'{seed}/{index}')


def integer(v):
    if type(v) is int:
        return v if -(1 << 63) <= v < 1 << 63 else None
    if isinstance(v, str):
        try:
            n = int(v)
            return n if str(n) == v and not -(1 << 63) <= n < 1 << 63 else None
        except ValueError:
            pass
    return None


def wire_int(v):
    return v if -(1 << 63) <= v < 1 << 63 else str(v)


def inhabited(d):
    k = d['kind']
    if k == 'empty':
        return False
    if k in ('record', 'class'):
        return all(inhabited(t) for _, t in d['fields'])
    if k == 'tuple':
        return all(map(inhabited, d['items']))
    if k == 'enum':
        return any(inhabited(t) for _, t in d['variants'])
    if k == 'newtype':
        return inhabited(d['value'])
    if k in ('list', 'set'):
        return d['lo'] == 0 or inhabited(d['item'])
    if k == 'map':
        return True
    return True


MAX_SIZE = 8192


def minimum_size(d):
    k = d['kind']
    if k == 'empty': return MAX_SIZE + 1
    if k in ('string', 'bytes'): return 1 + d['lo']
    if k in ('list', 'set'): return 1 + d['lo'] * minimum_size(d['item'])
    if k == 'tuple': return 1 + sum(map(minimum_size, d['items']))
    if k in ('record', 'class'): return 1 + sum(minimum_size(t) for _, t in d['fields'])
    if k == 'enum': return 1 + min((minimum_size(t) for _, t in d['variants']), default=MAX_SIZE + 1)
    if k == 'newtype': return minimum_size(d['value'])
    return 1


def value_size(d, v):
    k = d['kind']
    if k == 'string': return 1 + len(v)
    if k == 'bytes': return 1 + len(v['bytes']) // 2
    if k in ('list', 'set'): return 1 + sum(value_size(d['item'], x) for x in v)
    if k == 'map': return 1 + sum(value_size(d['key'], x) + value_size(d['value'], y) for x,y in v)
    if k == 'tuple': return 1 + sum(value_size(t,x) for t,x in zip(d['items'],v['tuple']))
    if k in ('record', 'class'): return 1 + sum(value_size(t,v[n]) for n,t in d['fields'])
    if k == 'optional': return 1 if v is None else 1 + value_size(d['item'],v)
    if k == 'enum': return 1 + value_size(next(t for n,t in d['variants'] if n == v['variant']),v['fields'])
    if k == 'newtype': return value_size(d['value'],v)
    return 1


def generate(d, rng, budget=MAX_SIZE):
    k = d['kind']
    if not inhabited(d) or minimum_size(d) > budget:
        raise ValueError('E-TST-001: no inhabitant within the generation size bound')
    def many(domains, allowance):
        required = sum(map(minimum_size, domains))
        out = []
        for t in domains:
            required -= minimum_size(t)
            v = generate(t, rng, allowance - required)
            allowance -= value_size(t,v)
            out.append(v)
        return out
    if k == 'int':
        lo, hi = int(d['lo']), int(d['hi'])
        a, b = max(lo, -1000), min(hi, 1000)
        return wire_int(rng.between(a, b) if a <= b else rng.between(lo, hi))
    if k == 'bool': return rng.between(0, 1) == 1
    if k == 'unit': return None
    if k == 'float': return {'float': str(rng.between(-1000, 1000))}
    if k == 'optional':
        return None if not inhabited(d['item']) or minimum_size(d['item']) >= budget or rng.between(0,4) == 0 else generate(d['item'],rng,budget-1)
    if k in ('string', 'bytes', 'list', 'set'):
        cost = minimum_size(d['item']) if k in ('list','set') else 1
        maximum = min(d['hi'], d['lo']+8, (budget-1)//cost)
        n = rng.between(d['lo'], maximum)
        if k == 'string': return ''.join(POOL[rng.between(0,len(POOL)-1)] for _ in range(n))
        if k == 'bytes': return {'bytes': ''.join(f'{rng.between(0,255):02x}' for _ in range(n))}
        out = many([d['item']]*n,budget-1)
        return out if k == 'list' else unique(out)
    if k == 'map':
        cost = minimum_size(d['key'])+minimum_size(d['value'])
        n = rng.between(0,min(8,(budget-1)//cost))
        vs = many([t for _ in range(n) for t in (d['key'],d['value'])],budget-1)
        out=[]
        for key,value in zip(vs[::2],vs[1::2]):
            if all(key != pair[0] for pair in out): out.append([key,value])
        return out
    if k == 'tuple': return {'tuple': many(d['items'],budget-1)}
    if k in ('record','class'): return dict(zip([n for n,_ in d['fields']],many([t for _,t in d['fields']],budget-1)))
    if k == 'newtype': return generate(d['value'],rng,budget)
    if k == 'enum':
        variants=[(n,t) for n,t in d['variants'] if inhabited(t) and minimum_size(t)<budget]
        n,t=variants[rng.between(0,len(variants)-1)]
        return {'variant':n,'fields':generate(t,rng,budget-1)}
    raise ValueError(f'E-TST-001: unsupported domain {k}')


def unique(values):
    out = []
    for v in values:
        if v not in out:
            out.append(v)
    return out


def valid(d, v):
    k = d['kind']
    if k == 'int':
        n = integer(v)
        return n is not None and int(d['lo']) <= n <= int(d['hi'])
    if k == 'bool':
        return type(v) is bool
    if k == 'unit':
        return v is None
    if k == 'empty':
        return False
    if k == 'float':
        return type(v) is dict and set(v) == {'float'} and isinstance(v['float'], str) and v['float'].lstrip('-').isdigit() and -1000 <= int(v['float']) <= 1000 and str(int(v['float'])) == v['float']
    if k == 'optional':
        return v is None or valid(d['item'], v)
    if k == 'string':
        return isinstance(v, str) and d['lo'] <= len(v) <= d['hi'] and all(not 0xd800 <= ord(c) <= 0xdfff for c in v)
    if k == 'bytes':
        return (type(v) is dict and set(v) == {'bytes'} and isinstance(v['bytes'], str) and len(v['bytes']) % 2 == 0
                and d['lo'] <= len(v['bytes']) // 2 <= d['hi'] and all(c in '0123456789abcdef' for c in v['bytes']))
    if k in ('list', 'set'):
        return type(v) is list and d['lo'] <= len(v) <= d['hi'] and all(valid(d['item'], x) for x in v) and (k != 'set' or unique(v) == v)
    if k == 'map':
        return type(v) is list and all(type(x) is list and len(x) == 2 and valid(d['key'], x[0]) and valid(d['value'], x[1]) for x in v) and len(unique([x[0] for x in v])) == len(v)
    if k == 'tuple':
        return type(v) is dict and set(v) == {'tuple'} and type(v['tuple']) is list and len(v['tuple']) == len(d['items']) and all(valid(t, x) for t, x in zip(d['items'], v['tuple']))
    if k in ('record', 'class'):
        return type(v) is dict and set(v) == {n for n, _ in d['fields']} and all(valid(t, v[n]) for n, t in d['fields'])
    if k == 'newtype':
        return valid(d['value'], v)
    if k == 'enum':
        return type(v) is dict and set(v) == {'variant', 'fields'} and any(v['variant'] == n and valid(t, v['fields']) for n, t in d['variants'])
    return False


def raw_shrinks(d, v):
    k = d['kind']
    if k == 'int':
        x = integer(v)
        target = max(int(d['lo']), min(0, int(d['hi'])))
        if x != target:
            yield wire_int(target)
            delta = abs(x - target)
            while delta > 1:
                delta //= 2
                yield wire_int(x - delta if x > target else x + delta)
    elif k == 'bool' and v:
        yield False
    elif k == 'float':
        for x in iter_shrinks({'kind': 'int', 'lo': '-1000', 'hi': '1000'}, int(v['float'])):
            yield {'float': str(x)}
    elif k == 'optional' and v is not None:
        yield None
        yield from iter_shrinks(d['item'], v)
    elif k in ('string', 'bytes', 'list', 'set', 'map'):
        items = list(v) if k == 'string' else list(bytes.fromhex(v['bytes'])) if k == 'bytes' else v
        lo = d.get('lo', 0)
        def pack(xs):
            return ''.join(xs) if k == 'string' else {'bytes': bytes(xs).hex()} if k == 'bytes' else xs
        if len(items) > lo:
            yield pack(items[:lo])
        chunk = len(items) // 2
        while chunk:
            for start in range(0, len(items), chunk):
                if len(items) - min(chunk, len(items) - start) >= lo:
                    yield pack(items[:start] + items[start + chunk:])
            chunk //= 2
        for i, x in enumerate(items):
            if k == 'string':
                cs = iter(['a'] if x != 'a' else [])
            elif k == 'bytes':
                cs = iter([0] if x != 0 else [])
            elif k == 'map':
                from itertools import chain
                cs = chain(([c, x[1]] for c in iter_shrinks(d['key'], x[0])),
                           ([x[0], c] for c in iter_shrinks(d['value'], x[1])))
            else:
                cs = iter_shrinks(d['item'], x)
            for c in cs:
                yield pack(items[:i] + [c] + items[i + 1:])
    elif k == 'tuple':
        for i, t in enumerate(d['items']):
            for c in iter_shrinks(t, v['tuple'][i]):
                xs = list(v['tuple']); xs[i] = c
                yield {'tuple': xs}
    elif k in ('record', 'class'):
        for n, t in d['fields']:
            for c in iter_shrinks(t, v[n]):
                yield dict(v, **{n: c})
    elif k == 'newtype':
        yield from iter_shrinks(d['value'], v)
    elif k == 'enum':
        for n, t in d['variants']:
            if n == v['variant']:
                for c in iter_shrinks(t, v['fields']):
                    yield {'variant': n, 'fields': c}
                break
            if inhabited(t) and minimum_size(t) < MAX_SIZE:
                yield {'variant': n, 'fields': generate(t, Rng(0))}


def iter_shrinks(d, v):
    import json
    seen = set()
    for c in raw_shrinks(d, v):
        if c != v and valid(d, c) and value_size(d, c) <= MAX_SIZE:
            key = json.dumps(c, sort_keys=True, ensure_ascii=False, separators=(',', ':'))
            if key not in seen:
                seen.add(key)
                yield c


def shrinks(d, v):
    return list(iter_shrinks(d, v))


def failure_key(status, evidence):
    if status == 'pass':
        return ('pass',)
    line = evidence.get('line', 0)
    actual = evidence.get('actual', '')
    named = isinstance(actual, str) and actual.startswith('failure ')
    return status, line, evidence.get('column', 0), actual if named or not line else ''


def minimise(domain, original, run, budget):
    current = deepcopy(original)
    status, evidence = run(deepcopy(current))
    key = failure_key(status, evidence)
    attempts = accepted = 0
    ended = False
    while status != 'pass':
        for candidate in iter_shrinks(domain, current):
            if attempts >= budget:
                ended = True
                break
            attempts += 1
            s, ev = run(deepcopy(candidate))
            if failure_key(s, ev) == key:
                current, evidence = candidate, ev
                accepted += 1
                break
        else:
            break
        if ended:
            break
    return {'minimal': current, 'attempts': attempts, 'shrinks': accepted, 'budget_ended': ended, 'evidence': evidence}
