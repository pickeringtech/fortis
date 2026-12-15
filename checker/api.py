"""API claim comparisons and opt-in effect lints (LR 11.2-11.3, X-807).

These consume checked declarations and summaries. They never contribute typing facts.
"""
from dataclasses import dataclass
import diagnostics
from tree import declarations, direct_tokens, find_all, tokens

CLAIMS = ('pure', 'noalloc')
EFFECTS = ('async', 'try', 'recovers')


@dataclass
class ApiFn:
    name: str
    modifiers: set
    line: int
    column: int


def signatures(ty):
    for name, d in sorted(ty.table.decls.items()):
        if not d.exported or d.module != ty.module:
            continue
        if d.kind == 'func' and d.sig is not None:
            yield name, d.sig, ty.function_label(d)
        for member, sig in sorted(d.methods.items()):
            if sig.exported or d.kind == 'interface':
                yield name + '.' + member, sig, ty.method_label(d, member)


def position(sig):
    tok = next((t for t in direct_tokens(sig.node) if t.text == 'func'), None) if sig.node else None
    return (tok.line, tok.col) if tok else (1, 1)


def exported(ty):
    return {name: ApiFn(name, ty.expanded_mods(sig), *position(sig)) for name, sig, _ in signatures(ty)}


def warning(code, message, rule, file, line, column, required, effect, witness):
    r = diagnostics.make(code, message, rule, file, line, column,
                         {'required_contract': required, 'violating_effect': effect, 'witness_path': witness})
    r['severity'] = 'warning'
    return r


def compare(old, new, file):
    show = lambda mods: ' '.join(sorted(mods)) or 'no modifiers'
    out = []
    for name, n in sorted(new.items()):
        if name not in old:
            continue
        o = old[name]
        changes = [(f'removes `{c}`', c) for c in CLAIMS if c in o.modifiers and c not in n.modifiers]
        changes += [(f'adds `{e}`', e) for e in EFFECTS if e not in o.modifiers and e in n.modifiers]
        for what, word in changes:
            out.append(warning('E-EFF-040', f'API change: exported `{name}` {what}; callers that relied on its previous signature may break',
                               'LANG-11-05', file, n.line, n.column, show(o.modifiers), word,
                               f'{name}: {show(o.modifiers)} -> {show(n.modifiers)}'))
    return sorted(out, key=lambda r: (r['line'], r['column']))


def generated_lines(tree) -> set:
    """The lines of the class that a module's `application` head generates (Platform 2.3): nobody can write a claim or
    a change there, since the code is not in the source, so no lint is reported on it (D-2411). fortis-types'
    `generated_lines`."""
    from checker.heads import heads_of_tree
    names = {h.name for h, _ in heads_of_tree(tree)}
    lines = set()
    for d in declarations(tree) if names else ():
        if d["kind"] == "class" and d["name"] in names:
            ts = tokens(d["node"])
            lines.update(range(ts[0].line, ts[-1].line + 1))
    return lines


def lints(ty, tree, strict=False, local=False):
    out = []
    generated = generated_lines(tree) if strict or local else set()
    if strict and not any(r.get('severity') == 'error' for r in ty.records):
        from checker.effect_report import observed, supported
        marked = observed(ty)
        for name, sig, label in signatures(ty):
            summary = ty.summaries.get(label)
            if sig.body is None or summary is None or position(sig)[0] in generated:
                continue
            mods = ty.expanded_mods(sig)
            # the effect report's rule (R30): a dependent operation is not an unconditional proof for a new API
            # claim, and the plan rejects `noalloc` on an observed function (D-964)
            proved = supported(ty, sig, summary, name in marked)
            for claim in CLAIMS:
                if claim not in mods and claim in proved:
                    out.append(warning('E-EFF-070', f'exported `{name}` supports `{claim}` but does not write the claim',
                                       'LANG-11-05', ty.dc.file, *position(sig), claim, claim, name))
    if local:
        for node in find_all(tree, 'letStmt'):
            ts = direct_tokens(node)
            if any(t.text == 'mut' for t in ts) and ts[0].line not in generated:
                tok = next(t for t in ts if t.text == 'let')
                out.append(warning('E-EFF-080', '`let mut` warns under the no-local-mutation lint: bind a fresh name for each new value, or compute it with a fold (11.2; D-915)',
                                   'LANG-11-02', ty.dc.file, tok.line, tok.col, 'no-local-mutation', 'no-local-mutation', 'let mut'))
    return sorted(out, key=lambda r: (r['line'], r['column']))


@dataclass
class Options:
    baseline: str | None = None
    strict: bool = False
    local: bool = False
    level_explicit: bool = False
    enable_explicit: bool = False

    def with_project(self, settings):
        from dataclasses import replace
        strict, local = settings
        return replace(self, strict=self.strict if self.level_explicit else strict,
                       local=self.local if self.enable_explicit else local)


def options(args):
    """Consume only these check options, leaving source paths and other command options intact."""
    out, rest = Options(), []
    i = 0
    while i < len(args):
        arg = args[i]
        if arg not in ('--api-baseline', '--lint-level', '--lint'):
            rest.append(arg)
            i += 1
            continue
        if i + 1 == len(args) or args[i + 1].startswith('--'):
            raise ValueError(f'{arg} needs a value')
        value = args[i + 1]
        if arg == '--api-baseline':
            out.baseline = value
        elif arg == '--lint-level':
            if value not in ('baseline', 'strict'):
                raise ValueError('--lint-level must be baseline or strict')
            out.strict = value == 'strict'
            out.level_explicit = True
        else:
            if value != 'no-local-mutation':
                raise ValueError('--lint supports no-local-mutation')
            out.local = True
            out.enable_explicit = True
        i += 2
    return out, rest
