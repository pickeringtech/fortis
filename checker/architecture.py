"""Opt-in checked hexagonal architecture (LR 4.7). Resolved identities, never type spellings."""
import diagnostics
import tree
from checker.types import Named, OptionalT, LoanT, Refined, TupleT, RecordT, FnT, DynamicT, TypeParam

LAYERS = ('domain', 'application', 'adapters')
CORE = ('collections', 'config', 'host', 'money', 'numeric', 'prelude', 'regex', 'security', 'text', 'time')
CORRECTIONS = {
    'E-ARC-001': 'Dependencies point inward: move this dependency into an adapter, and depend on a port the domain declares.',
    'E-ARC-002': 'Reach the database through a port, such as an interface the domain declares, and implement it in an adapter.',
    'E-ARC-003': 'Move this access into an adapter that implements a port.',
    'E-ARC-004': 'Use the hexagonal style and assign each source module to exactly one layer, leaving the entry as the root and tests outside the layers.',
}


def matches(prefix, module):
    return module == prefix or module.startswith(prefix + '.')


def block(raw):
    from project import architecture_parts, architecture_pairs
    if isinstance(raw, str) and raw.startswith('{'):
        raw = dict(architecture_pairs(raw))
    if not isinstance(raw, dict) or set(raw) - {'style', *LAYERS}:
        raise ValueError('unknown architecture key or malformed block')
    unquote = lambda s: s.strip().strip('\"\'')
    if unquote(raw.get('style', '')) != 'hexagonal':
        raise ValueError('unknown architecture style; expected hexagonal')
    out = {'style': 'hexagonal'}
    for layer in LAYERS:
        value = raw.get(layer, '[]').strip()
        out[layer] = [unquote(p) for p in architecture_parts(value, '[')]
    return out


def import_code(layer, target):
    if layer not in ('domain', 'application'):
        return ''
    if target in ('adapters', 'root') or (layer == 'domain' and target == 'application'):
        return 'E-ARC-001'
    if target.startswith('fortis.') and not any(matches('fortis.' + core, target) for core in CORE):
        return 'E-ARC-002'
    return ''


def record(code, module, layer, subject, file, tok=None):
    message = f'{module} ({layer}): {subject}. {CORRECTIONS[code]}'
    return diagnostics.make(code, message, 'LANG-04-07', file, tok.line if tok else 1, tok.col if tok else 1,
                            {'module': module, 'layer': layer, 'subject': subject, 'rule': code})


def policies(ps):
    """Validate each opted-in package's mapping against its visible, resolved graph."""
    policies, records = [], []
    for owner in ps.packages.values():
        if 'architecture' not in owner.manifest:
            continue
        file = owner.dir + '/project.yaml'
        def bad(subject, module=owner.name, layer='architecture'):
            records.append(record('E-ARC-004', module, layer, subject, file))
        try:
            config = block(owner.manifest['architecture'])
        except (ValueError, TypeError, AttributeError) as error:
            bad(str(error)); continue
        visible = dict(ps.visible_packages(owner)); visible[owner.name] = owner
        modules = {f'{p.name}.{m.path}': m for p in visible.values() for m in p.modules.values() if not m.test_only}
        root = f'{owner.name}.{owner.entry}' if owner.entry else ''
        assignment = {}
        for layer in LAYERS:
            for prefix in config[layer]:
                found = [name for name in modules if matches(prefix, name)]
                if not found:
                    bad(f'prefix {prefix} matches no module', prefix, layer)
                for name in found:
                    if name == root:
                        bad('entry module is inside a layer', name, layer)
                    if name in assignment and assignment[name] != layer:
                        bad('module is in two layers', name, layer)
                    assignment[name] = layer
        for name, m in modules.items():
            if m.package is owner and name != root and name not in assignment:
                bad('source module is in no layer', name)
        if root:
            assignment[root] = 'root'
        policies.append((owner, assignment))
        pending = [(modules[name], layer) for name, layer in assignment.items() if name in modules]
        visited = set()
        while pending:
            m, layer = pending.pop()
            if (m.file, layer) in visited:
                continue
            visited.add((m.file, layer))
            name = f'{m.package.name}.{m.path}'
            for imp in m.imports:
                target = '.'.join(imp['path'])
                pkg, rest = ps.split(m.package, imp['path'])
                dep = ps.visible_packages(m.package).get(pkg)
                path = '.'.join(rest) if rest else dep.root if dep else None
                imported = dep.modules.get(path) if dep else None
                if imported:
                    target = pkg + '.' + path
                code = import_code(layer, assignment.get(target, target))
                if code:
                    records.append(record(code, name, layer, f'import {target}', m.file, imp['token']))
                elif layer in ('domain', 'application') and target not in assignment and imported and not imported.test_only:
                    pending.append((imported, layer))
    return policies, records


def authority(dc, t, bounded=frozenset(), seen=frozenset()):
    """Follow wrappers and fields using nominal type identity; recursion terminates."""
    if t in seen:
        return False
    seen = seen | {t}
    if isinstance(t, TypeParam):
        return t.name in bounded
    if isinstance(t, (OptionalT, LoanT)):
        return authority(dc, t.inner, bounded, seen)
    if isinstance(t, Refined):
        return authority(dc, t.base, bounded, seen)
    if isinstance(t, TupleT):
        return any(authority(dc, x, bounded, seen) for x in t.items)
    if isinstance(t, RecordT):
        return any(authority(dc, x, bounded, seen) for _, x in t.fields)
    if isinstance(t, FnT):
        return any(authority(dc, x, bounded, seen) for x in (*t.params, t.ret))
    if isinstance(t, DynamicT):
        return authority(dc, t.iface, bounded, seen)
    if not isinstance(t, Named):
        return False
    if any(authority(dc, x, bounded, seen) for x in t.args):
        return True
    d = dc.resolve_type(t)
    if d is None:
        return False
    if t.interface_key() == "Authority" or dc.implements_core_authority(d):
        return True
    identity = (d.module, d.name)
    if identity in seen:
        return False
    seen = seen | {identity}
    parts = [v[0] for v in d.fields.values()] + [x for fields in d.variants.values() for _, x in fields]
    if d.alias is not None:
        parts.append(d.alias)
    sub = dc.type_substitution(d, t)
    return any(authority(dc, dc.subst(x, sub), bounded, seen) for x in parts)


def check_module(ty, mtree, module, policies):
    layers = sorted({mapping[module] for _, mapping in policies if mapping.get(module) in ('domain', 'application')})
    if not policies:
        return []
    dc = ty.dc
    out = []
    # One finding per declaration. Walk expression facts as well as written types, skipping test subtrees.
    from checker.decls import Decl
    declarations = list(dc.table.decls.values())
    for iface, target, home, node in dc.table.implement_blocks:
        if home != module:
            continue
        d = Decl('implement', f'implement {iface.show()} for {target.show()}', False, module, node=node)
        for member in tree.children(node):
            head = tree.find(member, 'methodHead')
            if head is not None:
                sig = dc.signature(head, True, tree.find(member, 'funcBody'))
                d.methods[sig.name] = sig
        declarations.append(d)
    for decl in declarations:
        if decl.module != module or decl.node is None:
            continue
        bounded = {name for name, iface in decl.where if authority(dc, iface)}
        types = [v[0] for v in decl.fields.values()] + list(decl.constants.values()) + list(decl.payload.values())
        types += [x for fields in decl.variants.values() for _, x in fields]
        if decl.alias is not None:
            types.append(decl.alias)
        if decl.aspect:                                  # an aspect takes its parameters and what it `needs` (D-1412)
            types += [t for _, t, _ in decl.aspect["params"] + decl.aspect["needs"]]
            types += [part[1] for part in (decl.aspect["after"], decl.aspect["on_failure"]) if part]
        for sig in ([decl.sig] if decl.sig else []) + list(decl.methods.values()):
            types += [t for _, t, _ in sig.params] + [sig.ret]
            bounded.update(name for name, iface in sig.where if authority(dc, iface))
        def walk(node, into=types):
            if not tree.is_node(node) or tree.name(node) == 'testDecl':
                return
            t = (ty.node_types or {}).get(id(node))
            if t is not None:
                into.append(t)
            for child in node[1]:
                walk(child, into)
        walk(decl.node)
        call_bounded = {name for name, iface in (*decl.where, *(decl.sig.where if decl.sig else ())) if authority(dc, iface)}
        caller = (module, f"function {decl.name}" if decl.kind == "func" else f"type {decl.name}")
        tok = tree.tokens(decl.node)[0]
        for sig in decl.methods.values():
            method_types = [t for _, t, _ in sig.params] + [sig.ret]
            walk(sig.body, method_types)
            method_bounded = {name for name, iface in (*decl.where, *sig.where) if authority(dc, iface)}
            for t in set(method_types):
                inner_type_uses(dc, t, policies, calls=ty.architecture_calls, caller=(module, f"method {decl.name}.{sig.name}"), tok=tok, bounded=method_bounded)
        for target, layer, name in sorted(set().union(*(inner_type_uses(dc, t, policies, calls=ty.architecture_calls, caller=caller, tok=tok, bounded=call_bounded) for t in set(types)))):
            out.append(record("E-ARC-003", target, layer, f"declaration {name} instantiated with authority in {module}.{decl.name}", dc.file, tree.tokens(decl.node)[0]))
        if any(authority(dc, t, bounded) for t in types):
            for layer in layers:
                out.append(record('E-ARC-003', module, layer, f'declaration {decl.name} contains authority', dc.file, tree.tokens(decl.node)[0]))
    return out


def type_parameters(t):
    if isinstance(t, TypeParam):
        return {t.name}
    if isinstance(t, (OptionalT, LoanT)):
        return type_parameters(t.inner)
    if isinstance(t, Refined):
        return type_parameters(t.base)
    if isinstance(t, DynamicT):
        return type_parameters(t.iface)
    parts = t.args if isinstance(t, Named) else t.items if isinstance(t, TupleT) else tuple(x for _, x in t.fields) if isinstance(t, RecordT) else (*t.params, t.ret) if isinstance(t, FnT) else ()
    return set().union(*(type_parameters(x) for x in parts))


def call_fact(ty, decl, sig, mapping, tok):
    bounded = {name for name, iface in ty.where_in_scope if authority(ty.dc, iface)}
    label = f'function {sig.name}' if decl.kind == 'func' else f'method {decl.name}.{sig.name}'
    return {'caller': (ty.module, ty.current_label), 'callee': (decl.module, label),
            'arguments': {key: (authority(ty.dc, value, bounded), type_parameters(value)) for key, value in mapping.items()},
            'file': ty.dc.file, 'token': tok}


def check_calls(calls, policies):
    """Propagate inner declarations' authority-free generic requirements through forwarding calls."""
    required = {}
    for fact in calls:
        module, _ = fact['callee']
        if any(mapping.get(module) in ('domain', 'application') for _, mapping in policies):
            required.setdefault(fact['callee'], set()).update(fact['arguments'])
    changed = True
    while changed:
        changed = False
        for fact in calls:
            for key in tuple(required.get(fact['callee'], ())):
                _, params = fact['arguments'].get(key, (False, set()))
                own = required.setdefault(fact['caller'], set())
                if not params <= own:
                    own.update(params); changed = True
    records, seen = [], set()
    for fact in calls:
        for key in sorted(required.get(fact['callee'], ())):
            if not fact['arguments'].get(key, (False, set()))[0]:
                continue
            module, label = fact['callee']
            layer = next((mapping[module] for _, mapping in policies if module in mapping), 'dependency')
            tok = fact['token']
            identity = (fact['file'], tok.line, tok.col, module, label)
            if identity in seen: continue
            seen.add(identity)
            records.append(record('E-ARC-003', module, layer, f'declaration {label} instantiated with authority through {key}', fact['file'], tok))
    return records


def inner_type_uses(dc, t, policies, seen=frozenset(), calls=None, caller=None, tok=None, bounded=frozenset()):
    """Concrete generic data declarations obey the same rule as generic functions."""
    if t in seen:
        return set()
    seen = seen | {t}
    found = set()
    if isinstance(t, Named):
        parts = list(t.args)
        d = dc.resolve_type(t)
        if d is not None:
            if calls is not None and t.args:
                calls.append({"caller": caller, "callee": (d.module, f"type {d.name}"), "arguments": {key: (authority(dc, value, bounded), type_parameters(value)) for key, value in zip(d.type_params, t.args)}, "file": dc.file, "token": tok})
            for _, mapping in policies:
                layer = mapping.get(d.module)
                if layer in ('domain', 'application') and any(authority(dc, arg, bounded) for arg in t.args):
                    found.add((d.module, layer, d.name))
            identity = (d.module, d.name)
            if identity not in seen:
                seen = seen | {identity}
                sub = dc.type_substitution(d, t)
                parts += [dc.subst(x, sub) for x in [v[0] for v in d.fields.values()] + [x for fs in d.variants.values() for _, x in fs] + ([d.alias] if d.alias else [])]
    elif isinstance(t, (OptionalT, LoanT)): parts = [t.inner]
    elif isinstance(t, Refined): parts = [t.base]
    elif isinstance(t, DynamicT): parts = [t.iface]
    elif isinstance(t, TupleT): parts = t.items
    elif isinstance(t, RecordT): parts = [x for _, x in t.fields]
    elif isinstance(t, FnT): parts = [*t.params, t.ret]
    else: parts = []
    for part in parts:
        found.update(inner_type_uses(dc, part, policies, seen, calls, caller, tok, bounded))
    return found
