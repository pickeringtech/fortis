"""Checked constructive property domains (LR 14, X-765). No runtime fallback."""
from checker.types import Named, Refined, OptionalT, TupleT, RecordT, INT_TYPES, int_bounds
from interpreter.testing_protocol import inhabited, minimum_size, MAX_SIZE

MAX_DEPTH = 8
MAX_LENGTH = 4096


def domain(dc, t, depth=0):
    def child(x):
        return domain(dc, x, depth + 1)
    def product(fields):
        return {'kind': 'record', 'fields': [[n, child(v)] for n, v in fields]}
    if isinstance(t, OptionalT):
        return {'kind': 'optional', 'item': child(t.inner)}
    if isinstance(t, TupleT):
        return {'kind': 'tuple', 'items': [child(x) for x in t.items]}
    if isinstance(t, RecordT):
        return product(t.fields)
    n = t.base if isinstance(t, Refined) else t
    if not isinstance(n, Named):
        raise ValueError(f'no automatic generator for {t.show()}')
    if not n.package:
        b = int_bounds(t)
        if b is not None:
            return {'kind': 'int', 'lo': str(b[0]), 'hi': str(b[1])}
        if n.name in ('Bool', 'Void', 'Never', 'Float', 'Float32'):
            return {'kind': {'Bool': 'bool', 'Void': 'unit', 'Never': 'empty', 'Float': 'float', 'Float32': 'float'}[n.name], **({'representation': n.name} if n.name in ('Float', 'Float32') else {})}
        if n.name in ('Decimal', 'Duration', 'Timestamp', 'Scalar'):
            return {'kind': 'int', 'representation': n.name, 'lo': '0' if n.name == 'Scalar' else '-1000', 'hi': '127' if n.name == 'Scalar' else '1000'}
        if n.name in ('String', 'Bytes', 'List', 'Set', 'Array'):
            lo, hi = (t.lo or 0, t.hi if t.hi is not None else MAX_LENGTH) if isinstance(t, Refined) else (0, MAX_LENGTH)
            if n.name == 'Array':
                try:
                    lo = hi = int(n.args[1].show().lstrip('#'))
                except (ValueError, IndexError):
                    raise ValueError('Array requires a concrete size') from None
            if lo > MAX_LENGTH:
                raise ValueError(f'minimum length {lo} exceeds generation bound {MAX_LENGTH}')
            out = {'kind': {'String': 'string', 'Bytes': 'bytes', 'List': 'list', 'Set': 'set', 'Array': 'list'}[n.name], 'lo': lo, 'hi': min(hi, MAX_LENGTH)}
            if n.name == 'Array':
                out['representation'] = 'Array'
            if n.name in ('List', 'Set', 'Array'):
                out['item'] = child(n.args[0])
            return out
        if n.name in ('Map', 'OrderedMap'):
            # an OrderedMap's runner builds it in key order (6.7; X-1174)
            return {'kind': 'map', **({'representation': 'OrderedMap'} if n.name == 'OrderedMap' else {}), 'key': child(n.args[0]), 'value': child(n.args[1])}
        if n.name != 'Ordering':
            raise ValueError(f'no automatic generator for {t.show()}')
    d = dc.resolve_type(n)
    if d is None or d.kind not in ('class', 'enum', 'type') or d.has_cleanup or d.lifetime:
        raise ValueError(f'no automatic generator for {t.show()}')
    if depth >= MAX_DEPTH:
        return {'kind': 'empty'}
    sub = dict(zip(d.type_params, n.args))
    # Substitution is the checker's own operation, including nested type arguments.
    def subbed(x):
        return dc.subst(x, sub)
    if d.kind == 'type':
        return {'kind': 'newtype', 'name': n.interface_key(), 'value': child(subbed(d.alias))}
    if d.kind == 'class':
        if d.module != dc.module_name and any(not exported for _, exported, _ in d.fields.values()):
            raise ValueError(f'the constructor of {t.show()} is not visible here')
        out = product([(name, subbed(ft)) for name, (ft, _, _) in d.fields.items()])
        return dict(out, kind='class', name=n.interface_key())
    return {'kind': 'enum', 'name': n.interface_key(), 'variants': [[name, product([(pn, subbed(pt)) for pn, pt in payload])] for name, payload in d.variants.items()]}


def checked_domain(dc, t):
    d = domain(dc, t)
    if not inhabited(d):
        raise ValueError(f'no inhabitant of {t.show()} within generation depth {MAX_DEPTH}')
    if minimum_size(d) > MAX_SIZE:
        raise ValueError(f"minimum input size exceeds generation bound {MAX_SIZE}")
    return d


# the capabilities a test runner supplies (LR 14, X-817); `Network`, limited to loopback, since v0.3 (R13, X-932)
TEST_CAPABILITIES = frozenset(("Clock", "Random", "Console", "FileSystem", "Environment", "Network"))

def test_capability(dc, t):
    """Resolve the core declaration, never a user declaration with the same spelling."""
    if not isinstance(t, Named) or t.args:
        return None
    d = dc.named_decl(t)
    return t.name if d is not None and d.module == "fortis.host" and t.name in TEST_CAPABILITIES else None
