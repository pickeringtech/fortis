"""Value-carried future effects, separate from nominal type identity (LR 11.3, X-764)."""
from dataclasses import dataclass, replace

from checker.effects import Summary
from checker.types import Named, OptionalT, LoanT, TupleT, RecordT, TypeParam, Unknown, FnT


@dataclass(frozen=True)
class Deferred:
    poll: Summary
    destroy: Summary
    pool_safe: bool = False  # proved Shareable environment without hidden loans
    # the parameter values (`$callable:p`, `$future:p`) whose own proofs the pool proof still waits on: a parameter's
    # value is proved where the call binds it (12.5; D-1612)
    pool_params: frozenset = frozenset()


def is_future(t):
    return isinstance(t, Named) and not t.package and t.name in ('Future', 'Task')


def flat(summary):
    result = Summary()
    result.imports(summary)
    result.footprint.update(summary.footprint)
    for (parameter, operation), claims in summary.terms.items():
        result.term(parameter, operation, claims)
    return result


def join(a, b):
    if a is None:
        return b
    if b is None:
        return a
    def merge(x, y):
        result = flat(x)
        result.imports(y)
        result.footprint.update(y.footprint)
        for (parameter, operation), claims in y.terms.items():
            result.term(parameter, operation, claims)
        return result
    return Deferred(merge(a.poll, b.poll), merge(a.destroy, b.destroy), a.pool_safe and b.pool_safe, a.pool_params | b.pool_params)


def map_values(t, visit, path=''):
    """Visit value positions only, never a callable's parameter or result signature."""
    if isinstance(t, FnT):
        return visit(t, path)
    if isinstance(t, Named):
        args = tuple(map_values(a, visit, path + f'.{i}') for i, a in enumerate(t.args))
        t = replace(t, args=args) if args else t
        return visit(t, path) if is_future(t) else t
    if isinstance(t, (OptionalT, LoanT)):
        return replace(t, inner=map_values(t.inner, visit, path + '.inner'))
    if isinstance(t, TupleT):
        return TupleT(tuple(map_values(a, visit, path + f'.{i}') for i, a in enumerate(t.items)))
    if isinstance(t, RecordT):
        return RecordT(tuple((k, map_values(a, visit, path + '.' + k)) for k, a in t.fields))
    return t


def has_local_cleanup(t):
    if isinstance(t, Named): return (not is_future(t) and t.deferred is not None) or any(has_local_cleanup(a) for a in t.args)
    if isinstance(t, (OptionalT, LoanT)): return has_local_cleanup(t.inner)
    if isinstance(t, TupleT): return any(has_local_cleanup(a) for a in t.items)
    if isinstance(t, RecordT): return any(has_local_cleanup(a) for _, a in t.fields)
    return False


def forget_local_cleanup(t):
    """A constructor's local cleanup proof never constrains an opaque boundary."""
    if not has_local_cleanup(t): return t
    if isinstance(t, Named):
        args = tuple(forget_local_cleanup(a) for a in t.args)
        if all(a is b for a, b in zip(args, t.args)) and (t.deferred is None or is_future(t)): return t
        return replace(t, args=args, deferred=t.deferred if is_future(t) else None)
    if isinstance(t, (OptionalT, LoanT)):
        return replace(t, inner=forget_local_cleanup(t.inner))
    if isinstance(t, TupleT): return TupleT(tuple(forget_local_cleanup(a) for a in t.items))
    if isinstance(t, RecordT): return RecordT(tuple((k, forget_local_cleanup(a)) for k, a in t.fields))
    return t


def facts(t):
    result = []
    def visit(value, path):
        if value.deferred is not None:
            result.append((path, value.deferred.poll.semantic_key(), value.deferred.destroy.semantic_key(), value.deferred.pool_safe, tuple(sorted(value.deferred.pool_params))))
        return value
    if t is not None:
        map_values(t, visit)
    return tuple(result)


def parameter_type(t, parameter):
    def visit(value, path):
        poll, destroy = Summary(), Summary()
        key = ('$callable:' if isinstance(value, FnT) else '$future:') + parameter + path
        if not isinstance(value, FnT):
            poll.term(key, 'poll')
        else:
            poll.cancel_params.add(key)
        destroy.term(key, 'destroy')
        # a parameter's value is as pool-safe as the argument the call binds to it (12.5; D-1612)
        return replace(value, deferred=Deferred(poll, destroy, True, frozenset({key})))
    return map_values(t, visit)


def bind_parameters(t, parameter, mapping):
    def visit(value, path):
        mapping[('$callable:' if isinstance(value, FnT) else '$future:') + parameter + path] = value
        return value
    map_values(t, visit)


class FutureAnalysis:
    def future_operation(self, value, operation):
        if value.deferred is not None:
            return flat(value.deferred.poll if operation == 'poll' else value.deferred.destroy)
        result = Summary(authority_exclusions=set(), cancels=isinstance(value, FnT))
        # Missing value facts at an opaque boundary give permissions, never purity.
        for effect in ('alloc', 'io', 'mutate', 'nondet'):
            result.add_uncertain(effect, 'proved', 'possible')
        if isinstance(value, FnT) and not value.dynamic:
            # a `dynamic fn`'s destruction is charged without `block`, as a `dynamic I`'s is: no closure whose
            # environment's destruction may block becomes one (11.3; X-881, X-875)
            result.add_uncertain('block', 'proved', 'possible')
        elif operation != 'destroy':
            result.add_uncertain('recovers', 'proved', 'possible')
        return result

    def resolve_future_summary(self, summary, mapping, tok, receiver, places, env):
        saved, self.eff = self.eff, Summary()
        try:
            self.import_call(summary, tok, receiver, places, env, False, [])
            self.instantiate_terms(summary, mapping, tok)
            self.eff.cancels, parameters = self.cancellation(self.eff.cancels, self.eff.cancel_params, mapping, tok)
            self.eff.cancel_params = set(parameters)
            self.eff.cancel_guards = {(self.subst(t, mapping), *self.cancellation(d, p, mapping, tok))
                                     for t, d, p in self.eff.cancel_guards}
            return self.eff
        finally:
            self.eff = saved

    def resolve_future_type(self, value, mapping, tok, receiver, places, env):
        def visit(t, path):
            if t.deferred is None:
                return t
            poll = self.resolve_future_summary(t.deferred.poll, mapping, tok, receiver, places, env)
            destroy = self.resolve_future_summary(t.deferred.destroy, mapping, tok, receiver, places, env)
            # the parameter values the proof waits on take the proofs of the arguments the call binds (D-1612)
            safe, params = t.deferred.pool_safe, set()
            for key in t.deferred.pool_params:
                if key not in mapping:
                    params.add(key)
                    continue
                proof = self.env_proof(mapping[key])
                if proof is None:
                    safe = False
                else:
                    params |= proof
            return replace(t, deferred=Deferred(poll, destroy, safe, frozenset(params)))
        return map_values(value, visit)

    def complete_future_values(self, value):
        def visit(t, path):
            return t if t.deferred is not None else replace(t, deferred=Deferred(self.future_operation(t, 'poll'), self.future_operation(t, 'destroy')))
        return map_values(value, visit)

    def note_future_return(self, value):
        if self.ret_type is not None and not isinstance(self.ret_type, Unknown):
            value = self.with_closure(self.ret_type, value)
        if facts(value):
            self.eff.returned = value if self.eff.returned is None else self.with_closure(self.eff.returned, value)

    def import_future(self, value, tok, pool=False):
        summary = self.future_operation(value, 'poll')
        summary.cancel_guards = self.check_cancellation_guards(summary.cancel_guards, {}, tok)
        saved = self.eff.needs_auth
        self.eff.imports(summary, tok, {'fail', 'block'} if pool else {'fail'})
        self.eff.footprint.update(summary.footprint)
        for (parameter, operation), claims in summary.terms.items():
            self.eff.term(parameter, operation, claims)
        if summary.authorities:
            self.eff.needs_auth = saved


def returned_text(value):
    rows = []
    def describe(summary):
        return summary.show() + f" authorities {sorted(summary.authorities)} needs_auth {summary.needs_auth}"
    def visit(t, path):
        if t.deferred is not None:
            rows.append((path, f"result{path}: poll {describe(t.deferred.poll)} destroy {describe(t.deferred.destroy)}"))
        return t
    if value is not None:
        map_values(value, visit)
    return " returns [" + "; ".join(row for _, row in sorted(rows)) + "]" if rows else ""


def declared_terms(signature, summary):
    for parameter, value, mode in signature.params:
        if mode.lstrip('.') != 'owned':
            continue
        def visit(t, path):
            key = ('$callable:' if isinstance(t, FnT) else '$future:') + parameter + path
            if not isinstance(t, FnT):
                summary.term(key, 'poll')
            summary.term(key, 'destroy')
            return t
        map_values(value, visit)
