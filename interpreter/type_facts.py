"""Runtime constants resolved by the existing type checker (LR 6.10)."""
from checker.decls import DeclChecker
from checker.typer import Typer
from checker.types import Named, FnT, strip_loan
from checker.literals import literal_type
from tree import tokens, children
from lexer import Token
import os


def array_sizes(module, library, file, module_name="main", package="", session=None, entry="main"):
    """Keep each constructor's checked size, including sizes supplied by its expected type.

    These facts belong to source positions, never to the last constructor executed. The
    linker obtains them before renaming type tokens. Positions also cover expressions
    parsed from interpolation holes, which have different node identities at runtime.
    """
    if not any(t.text in ("Array", "FixedList", "FixedMap") or (t.kind == "STR" and any(k in t.text for k in ("Array", "FixedList", "FixedMap"))) for t in tokens(module)):
        return {}
    dc = DeclChecker(library, file, module_name, package, session, entry)
    dc.load(module)
    sizes = {}
    class RuntimeTyper(Typer):
        def type_primary(self, node, env, expected):
            result = super().type_primary(node, env, expected)
            ty = strip_loan(result)
            if isinstance(ty, FnT):
                ty = strip_loan(ty.ret)
            if isinstance(ty, Named) and ty.name in ("Array", "FixedList", "FixedMap") and not ty.package and len(ty.args) >= 2 and node is not None and not isinstance(node, Token):
                # The constructor's own type reference survives a longer postfix chain.
                ts = tokens(children(node)[0])
                if ts:
                    try:
                        sizes[os.path.abspath(file), ts[0].line, ts[0].col] = literal_type(Token("INT", ty.args[-1].show().lstrip("#"), ts[0].line, ts[0].col)).lo
                    except ValueError:
                        pass
            return result
    RuntimeTyper(dc).run(module)
    return sizes


def property_domains(module, library, file, module_name="main", package="", session=None, entry="main"):
    """Retain checked property domains before the linker renames nominal type tokens."""
    import tree
    from tree import find, direct_tokens, name
    from checker.testing import checked_domain
    properties = [d for d in tree.declarations(module) if d['kind'] == 'property']
    if not properties:
        return {}
    dc = DeclChecker(library, file, module_name, package, session, entry)
    dc.load(module)
    out = {}
    for d in properties:
        fields = []
        pl = find(d['node'], 'paramList')
        for param in children(pl) if pl is not None else []:
            if name(param) != 'param':
                continue
            pn = direct_tokens(param)[0].text
            pt = dc.type_of(find(find(param, 'paramType'), 'type'))
            fields.append([pn, checked_domain(dc, pt)])
        title = next(t.text[1:-1] for t in direct_tokens(d['node']) if t.kind == 'STR')
        out[title] = {'kind': 'record', 'fields': fields}
    return out


def optional_depth(ty):
    from checker.types import OptionalT, strip_loan as strip
    depth = 0
    ty = strip(ty) if ty is not None else None
    while isinstance(ty, OptionalT):
        depth += 1
        ty = strip(ty.inner)
    return depth


def never_bottom(ty):
    """Whether ty is Never under any number of optional layers (X-824; D-887).

    Such a value widens to a deeper optional by its uninhabited payload, keeping every
    presence tag: it is never injected into a further present layer.
    """
    from checker.types import OptionalT, Named, strip_loan as strip
    ty = strip(ty) if ty is not None else None
    while isinstance(ty, OptionalT):
        ty = strip(ty.inner)
    return isinstance(ty, Named) and not ty.package and ty.name == "Never" and not ty.args


def optional_actions(module, library, file, module_name="main", package="", session=None, entry="main", by_node=False, local_paths=None, page_endpoints=None, variant_uses=None):
    """Checked injections and narrowed reads, keyed by syntax kind and source span (X-800).

    The evaluator has no erased generic type information. Record representation operations
    before linking renames declarations, just as array sizes retain their checked context.
    Only expression boundaries inject; grammar forwarding nodes must not inject twice.
    Effect convergence still runs in full; only the final pass records representation facts.
    The same pass can retain proved LocalPath literal sites before linking renames their kit type, and the enum, by its
    module and name, that the checker gave each variant written without its enum's name (9.7; D-2292).
    """
    from checker.types import strip_loan as strip
    from tree import name, find, direct_tokens
    dc = DeclChecker(library, file, module_name, package, session, entry)
    dc.load(module)
    if page_endpoints is not None:
        # Retain resolved result identities before linking renames type tokens.
        from checker.http import page_result
        typer = Typer(dc)
        for decl in dc.table.decls.values():
            if decl.module != module_name or decl.package != package:
                continue
            for sig in ([decl.sig] if decl.sig is not None else []) + list(decl.methods.values()):
                if page_result(typer, sig.ret):
                    page_endpoints.add(optional_site(file, sig.node))
    out = {}
    repr_depth = {}
    inferred = {}
    expressions = {}
    success_extra = {}
    def note(node, count):
        key = id(node) if by_node else optional_site(file, node)
        if count:
            out[key] = (node, count) if by_node else count
        else:
            out.pop(key, None)
    def represented(node, fallback):
        if id(node) in repr_depth:
            return repr_depth[id(node)][1]
        ks = children(node)
        if len(ks) == 1 and not isinstance(ks[0], Token):
            return represented(ks[0], fallback)
        if name(node) == 'primaryExpr' and ks and isinstance(ks[0], Token) and ks[0].text == '(':
            return represented(ks[1], fallback)
        return fallback
    class RuntimeTyper(Typer):
        def infer(self, node, env, expected=None):
            if not self.final_pass:
                return super().infer(node, env, expected)
            if name(node) in ('expr', 'constExpr'):
                note(node, 0)
            ty = super().infer(node, env, expected)
            if local_paths is not None and name(node) == 'literal':
                from checker.http import is_kit_type
                if is_kit_type(self, strip(ty), 'fortis.http.server', ('LocalPath',)):
                    tok = tokens(node)[0]
                    local_paths.add((os.path.abspath(file), tok.line, tok.col))
            depth = optional_depth(ty)
            kids = children(node)
            inferred[id(node)] = (node, ty)
            if name(node) == 'equalityExpr' and len(kids) == 3:
                left = inferred.get(id(kids[0]))
                right = inferred.get(id(kids[2]))
                if left is not None and right is not None and not any(never_bottom(actual) for _, actual in (left, right)):
                    common = max(optional_depth(left[1]), optional_depth(right[1]))
                    for operand, actual in ((kids[0], left[1]), (kids[2], right[1])):
                        if not never_bottom(actual):
                            note(operand, max(0, common - optional_depth(actual)))
            if len(kids) == 1 and not isinstance(kids[0], Token):
                depth = represented(kids[0], depth)
            elif name(node) == 'primaryExpr' and kids and isinstance(kids[0], Token) and kids[0].text == '(':
                depth = represented(kids[1], depth)
            elif name(node) in ('ifExpr', 'matchExpr'):
                target = expected or self.storage_expected
                if target is not None:
                    depth = max(depth, optional_depth(target))
            if name(node) in ('expr', 'constExpr') and expected is not None and not never_bottom(ty):
                injection = max(0, optional_depth(expected) - depth)
                note(node, injection)
                depth += injection
            repr_depth[id(node)] = (node, depth)
            if name(node) in ('expr', 'constExpr') and tokens(node):
                first = tokens(node)[0]
                expressions[first.line, first.col] = node
            return ty

        def unify_branches(self, types, what, expected=None):
            result = super().unify_branches(types, what, expected)
            if not self.final_pass:
                return result
            for actual, tok in types:
                node = expressions.get((tok.line, tok.col))
                if node is None or never_bottom(actual):
                    continue
                depth = represented(node, optional_depth(actual))
                extra = max(0, optional_depth(result) - depth)
                if extra:
                    key = id(node) if by_node else optional_site(file, node)
                    prior = out.get(key, (node, 0))[1] if by_node else out.get(key, 0)
                    note(node, prior + extra)
                    repr_depth[id(node)] = (node, depth + extra)
            return result

        def outcome(self, node, env, expected):
            ty = super().outcome(node, env, expected)
            if not self.final_pass:
                return ty
            kids = children(node)
            words = [k.text for k in kids if isinstance(k, Token)]
            if len(kids) > 1 and (words[:2] == ['or', 'recover'] or words[:1] == ['catch']):
                # the success value takes the present layers the expression's deeper optional type adds (`opt(k) or
                # recover null` with `opt` giving an `Int?`, stored in an `(Int?)?`); the injection is noted on the
                # outcome operand, whose failure it leaves as it is, and the recovered value is already of the
                # expression's type (6.8; D-952)
                left = inferred.get(id(kids[0]))
                if left is not None:
                    ls = strip(left[1])
                    success = ls.args[0] if isinstance(ls, Named) and not ls.package and ls.name == 'Outcome' and ls.args else ls
                    if not never_bottom(success):
                        extra = max(0, optional_depth(ty) - optional_depth(success))
                        key = id(kids[0]) if by_node else optional_site(file, kids[0])
                        prior = (out.get(key, (kids[0], 0))[1] if by_node else out.get(key, 0)) - success_extra.get(key, 0)
                        success_extra[key] = extra
                        note(kids[0], prior + extra)
            return ty

        def primary(self, node, env, expected):
            ty = super().primary(node, env, expected)
            if not self.final_pass:
                return ty
            kids = children(node)
            if isinstance(kids[0], Token) and kids[0].kind == 'LOWER':
                note(node, -max(0, optional_depth(self.root_type(kids[0], env)) - optional_depth(ty)))
            return ty

        def marker(self, node, env):
            if not self.final_pass:
                return super().marker(node, env)
            declared = self.declared_type(find(node, 'place'), env) if len(children(node)) == 2 else None
            ty = super().marker(node, env)
            if declared is not None:
                note(node, -max(0, optional_depth(declared) - optional_depth(ty)))
            return ty

        def apply_postfix(self, ty, pf, env, temporary=False, for_receiver=False):
            result = super().apply_postfix(ty, pf, env, temporary, for_receiver=for_receiver)
            if not self.final_pass:
                return result
            kids = children(pf)
            if self.coll_path and kids and isinstance(kids[0], Token) and kids[0].text == '.' and len(kids) > 1 and name(kids[1]) == 'memberName':
                path = self.coll_path + '.' + tokens(kids[1])[0].text
                narrowed = self.fact_type(path, result)
                note(pf, -max(0, optional_depth(result) - optional_depth(narrowed)))
            return result
    typer = RuntimeTyper(dc)
    typer.run(module)
    if variant_uses is not None:
        variant_uses.update({(os.path.abspath(file), line, col): use for (line, col), use in typer.bare_variant_uses.items()})
    if by_node:
        # Library bodies share source coordinates with user files. Keep zero actions
        # too, so a library node can never inherit a user's operation at that span.
        pending = [module] + [node for node, _ in repr_depth.values()]
        while pending:
            node = pending.pop()
            if isinstance(node, Token):
                continue
            key = id(node)
            if key not in out:
                out[key] = (node, 0)
            pending.extend(c for c in children(node) if not isinstance(c, Token) and id(c) not in out)
    return out


def optional_site(file, node):
    from tree import name
    ts = tokens(node)
    return (os.path.abspath(file), name(node), ts[0].line, ts[0].col, ts[-1].line, ts[-1].col) if ts else None


def test_capabilities(module, library, file, module_name="main", package="", session=None, entry="main"):
    """Resolve test authority by declaration identity before linking (X-817)."""
    import tree
    from tree import find, direct_tokens, name
    from checker.testing import test_capability
    tests = [d for d in tree.declarations(module) if d['kind'] == 'test' and any(name(c) == 'paramList' for c in children(d['node']))]
    if not tests:
        return {}
    dc = DeclChecker(library, file, module_name, package, session, entry)
    dc.load(module)
    out = {}
    for d in tests:
        params = []
        pl = next((c for c in children(d['node']) if name(c) == 'paramList'), None)
        for param in children(pl) if pl is not None else []:
            if name(param) != 'param':
                continue
            ty = dc.type_of(find(find(param, 'paramType'), 'type'))
            cap = test_capability(dc, ty)
            if cap is None:
                raise ValueError('unsupported test capability: ' + ty.show())
            params.append((direct_tokens(param)[0].text, cap))
        title = next(t.text[1:-1] for t in direct_tokens(d['node']) if t.kind == 'STR')
        out[title] = params
    return out
