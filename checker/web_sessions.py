"""Cookie-session type rules (Platform 8.2, X-995 and X-999).

Authenticator erases its adapter. Composition therefore proves API-only provenance,
following immutable local bindings and closed local factories; unknown provenance
is refused rather than allowing a session to hide behind its public type.
"""
from tree import tokens, direct_tokens, find, find_all, children, name
from checker import heads
from checker.literals import strip, known


def prepare(ty, mtree):
    ty.web_session_heads = [(ty.dc, h) for h, _ in heads.heads_of_tree(mtree)]
    entry = ty.dc.entry_module
    if entry and entry != ty.module:
        for lib in getattr(ty.dc.session, 'web_entry_libraries', (ty.dc.lib,)):
            module = lib.modules.get(entry)
            if module is None:
                continue
            app_heads = heads.heads_of_tree(module.tree)
            if app_heads:
                from checker.decls import DeclChecker
                home = DeclChecker(lib, ty.dc.file, entry, module.package, ty.dc.session, entry)
                home.load(module.tree)
                ty.web_session_heads += [(home, h) for h, _ in app_heads]
            break



def body_at(ty, tok):
    bodies = []
    for d in ty.table.decls.values():
        if d.module != ty.module:
            continue
        for sig in ([d.sig] if d.sig else []) + list(d.methods.values()):
            if sig.body is not None:
                ts = tokens(sig.body)
                if ts and (ts[0].line, ts[0].col) <= (tok.line, tok.col) <= (ts[-1].line, ts[-1].col):
                    bodies.append(sig.body)
    if not bodies:
        # a test's body is no declaration's: the proof follows its locals as a function's (D-2871)
        block = getattr(ty, 'test_block', None)
        ts = tokens(block) if block is not None else []
        if ts and (ts[0].line, ts[0].col) <= (tok.line, tok.col) <= (ts[-1].line, ts[-1].col):
            return block
    return min(bodies, key=lambda b: len(tokens(b))) if bodies else None


def api_only(ty, e, body, seen=()):
    if e is None or len(seen) > 32:
        return False
    ts = [t for t in tokens(e) if t.kind != 'NL']
    while ts and ts[0].text in ('move', 'copy'):
        ts = ts[1:]
    key = tuple((t.line, t.col) for t in ts)
    if not ts or key in seen:
        return False
    seen = seen + (key,)
    # Failure propagation cannot replace the successful adapter. Recovery can,
    # so only the outer `or fail` keeps this provenance (including a mapped error).
    outcome = find(e, 'outcomeExpr')
    words = direct_tokens(outcome) if outcome is not None else []
    if outcome is not None and tokens(outcome) == tokens(e) and len(words) >= 2 and words[0].text == 'or' and words[1].text == 'fail':
        return api_only(ty, next((c for c in children(outcome) if name(c) == 'coalesceExpr'), None), body, seen)
    if body is not None:
        use = (ts[0].line, ts[0].col)
        for closure in find_all(body, 'lambda'):
            span = tokens(closure)
            if span and (span[0].line, span[0].col) <= use <= (span[-1].line, span[-1].col):
                params = find(closure, 'lambdaParams')
                if params is not None and any(tokens(p)[0].text == ts[0].text for p in find_all(params, 'lambdaParam')):
                    return False
    # One immutable local definition is a proof; ambiguous shadowing and mutable
    # storage are deliberately not approximated by whichever write appears first.
    if len(ts) == 1 and body is not None:
        use = (ts[0].line, ts[0].col)
        bindings = []
        for block in find_all(body, 'block'):
            span = tokens(block)
            if not span or not (span[0].line, span[0].col) <= use <= (span[-1].line, span[-1].col):
                continue
            for statement in children(block):
                if name(statement) != 'statement':
                    continue
                for binding in children(statement):
                    words = direct_tokens(binding)
                    if name(binding) == 'letStmt' and len(words) > 1 and words[1].text == ts[0].text and (words[0].line, words[0].col) < use:
                        bindings.append(binding)
        if len(bindings) != 1 or any(t.text == 'mut' for t in direct_tokens(bindings[0])):
            return False
        return api_only(ty, find(bindings[0], 'expr'), body, seen)
    opening = next((i for i, t in enumerate(ts) if t.text == '('), None)
    if opening is None or ts[-1].text != ')':
        return False
    depth = 0
    for i, t in enumerate(ts[opening:]):
        depth += (t.text == '(') - (t.text == ')')
        if depth == 0 and opening + i != len(ts) - 1:
            return False
    path = ''.join(t.text for t in ts[:opening])
    if '.' in path:
        owner, method = path.rsplit('.', 1)
        d = ty.table.get(owner)
        if method == 'verifier' and opening >= 2 and (ts[opening - 1].line, ts[opening - 1].col) in getattr(ty, 'issuer_verifiers', ()):
            return True                     # `issuer.verifier(...)`, on a value of the kit's `Issuer` (X-1417)
        if d is not None and d.module == 'fortis.security':
            if (d.name, method) in (('ApiKeys', 'header'), ('ApiKeys', 'scoped'), ('Bearer', 'token'), ('Bearer', 'scoped'), ('Jwt', 'verifier')):
                return True
            if d.name == 'Authenticators' and method == 'of':
                al = find(e, 'argList')
                return al is not None and all(api_only(ty, ty.arg_expr(a), body, seen) for a in ty.arg_nodes(al))
        return False
    if body is not None and any(sig.body is body and any(p[0] == path for p in sig.params)
                                for d in ty.table.decls.values() for sig in ([d.sig] if d.sig else []) + list(d.methods.values())):
        return False
    if body is not None and any(len(direct_tokens(n)) > 1 and direct_tokens(n)[1].text == path for n in find_all(body, 'letStmt')):
        return False
    d = ty.table.get(path)
    if d is None or d.module != ty.module or d.sig is None or d.sig.body is None:
        return False
    target = d.sig.body
    returns = [find(st, 'expr') for st in find_all(target, 'statement') if direct_tokens(st) and direct_tokens(st)[0].text == 'return']
    if not returns and find(target, 'block') is None:
        returns = [find(target, 'expr')]
    return bool(returns) and all(api_only(ty, value, target, seen) for value in returns)


def check_call(ty, owner, where, tok, substitutions, args):
    if owner is None:
        return
    if owner.module == 'fortis.security.issuers' and owner.name == 'Issuer' and where.endswith('.verifier'):
        # an issuer's verifier checks tokens, an API credential, which `api_only` then proves by this call (X-1417)
        ty.issuer_verifiers = getattr(ty, 'issuer_verifiers', frozenset()) | {(tok.line, tok.col)}
    if owner.module == 'fortis.security.sessions' and owner.name == 'Sessions' and where.endswith('.cookie'):
        caller = substitutions.get('C')
        if caller is not None and known(caller):
            for iface in ('Identity', 'Codec'):
                # Identity is a kit marker, Codec is the prelude bundle.
                key = iface
                if not ty.dc.proves_interface(strip(caller), key):
                    ty.typ('E-TYP-090', f'Sessions.cookie needs `C` to implement {iface}; {caller.show()} does not (Platform 8.2)', tok, iface, caller.show(), where, 'LANG-06-10')
    if owner.module == 'fortis.http.server' and owner.name == 'Session' and where.endswith('.start'):
        caller = substitutions.get('C')
        if caller is not None and known(caller):
            for home, head in getattr(ty, 'web_session_heads', []):
                want = home.table.get(head.caller.text) if head.caller else None
                actual = ty.decl_of(strip(caller))
                if want is None or actual is None or not heads._same(actual, want) or strip(caller) != want.as_named():
                    expected = head.caller.text if head.caller else 'a caller: entry'
                    ty.typ('E-TYP-040', f'Session.start needs the caller of application {head.name}: {expected}; got {caller.show()} (Platform 8.2)', tok, expected, caller.show(), 'Session.start', 'LANG-06-01')
    if owner.module == 'fortis.security' and owner.name == 'Authenticators' and where.endswith('.of'):
        body = body_at(ty, tok)
        if any(not api_only(ty, e, body) for _, _, e in args):
            ty.typ('E-TYP-040', 'Authenticators.of needs two provably API-credential authenticators; a session authenticator or unknown adapter cannot be combined: pass the session authenticator directly to run(authenticate:) (Platform 8.2)', tok, 'API-credential authenticators', 'session or unknown adapter', 'Authenticators.of', 'LANG-06-01')


def callable_value(ty, owner, sig, tok):
    if (owner.module, owner.name, sig.name) in (
            ('fortis.security.sessions', 'Sessions', 'cookie'),
            ('fortis.security', 'Authenticators', 'of')):
        ty.typ('E-TYP-040', f'{owner.name}.{sig.name} must be called directly so its session checks run: wrap the call in a lambda with typed parameters (Platform 8.2)', tok,
               'a direct call', 'a stored session-sensitive function', sig.name, 'LANG-06-01')
        return True
    return False
