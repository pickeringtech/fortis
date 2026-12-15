"""Source reachability for test runs (Programme 8.1; X-819, X-820).

Installed only for coverage reports and coverage-guided fuzzing. The ordinary interpreter has no recording calls.
The source inventory rules are shared with the production runner.
"""
import json
from pathlib import Path
from functools import wraps
import tree
from tree import name, children, tokens, find
from lexer import Token
from interpreter.values import Failure
from interpreter.records import json_line
from interpreter.records import shown_path

RULES = json.loads((Path(__file__).resolve().parents[1] / 'reference/coverage.json').read_text(encoding='utf-8'))


def below(hit, total, minimum):
    return minimum is not None and total != 0 and hit * 100 < minimum * total


class Report:
    def __init__(self):
        self.modules = {}
        self.trial_keys = set()

    def module(self, module, file, source_file=None, place=None):
        m = self.modules.setdefault(module, dict(file=file, source_file=source_file or file, lines={}, branches={}, failures={}, place=None))
        if place is not None and place[0]:
            m['place'] = place       # (origins, source_lines) of an elaborated module (D-3016)
        return m

    def merge(self, other):
        for key, value in other.modules.items():
            dest = self.module(key, value['file'], value['source_file'], value.get('place'))
            for category in ('lines', 'branches', 'failures'):
                for site, hit in value[category].items():
                    dest[category][site] = dest[category].get(site, False) or hit

    def start_trial(self):
        self.trial_keys.clear()

    def records(self):
        out = []
        total = {k: dict(hit=0, total=0) for k in ('lines', 'branches', 'failures')}
        from elaboration import coverage_lines
        for key, m in sorted(self.modules.items()):
            # an elaborated module's sites at the source's lines, without the code a kit generated (D-3016)
            place = m.get('place') or (None, 0)
            sites = dict(lines=coverage_lines(m['lines'], *place), branches=coverage_lines(m['branches'], *place), failures=m['failures'])
            r = dict(kind='coverage', module=key, file=m['file'], rule='PROG-TST-01',
                     line_hits=[dict(line=k, hit=v) for k, v in sorted(sites['lines'].items())],
                     branch_hits=[dict(line=k[0], column=k[1], kind=k[2], outcome=k[3], hit=v) for k,v in sorted(sites['branches'].items())],
                     failure_hits=[dict(function=k[0], failure=k[1], hit=v) for k,v in sorted(m['failures'].items())])
            for category in total:
                r[category] = dict(hit=sum(sites[category].values()), total=len(sites[category]))
                for k in ('hit', 'total'): total[category][k] += r[category][k]
            out.append(r)
        out.append(dict(kind='coverage', module='total', file='', rule='PROG-TST-01', line_hits=[], branch_hits=[], failure_hits=[], **total))
        return out

    def lcov(self):
        out = []
        for r in self.records()[:-1]:
            out += ['TN:', 'SF:' + self.modules[r['module']]['source_file']]
            out += [f"DA:{x['line']},{int(x['hit'])}" for x in r['line_hits']]
            sites = {}
            for x in r['branch_hits']:
                site = (x['line'], x['column'], x['kind'])
                block = sites.setdefault(site, len(sites))
                out.append(f"BRDA:{x['line']},{block},{x['outcome']},{int(x['hit'])}")
            out += [f"LF:{r['lines']['total']}", f"LH:{r['lines']['hit']}",
                    f"BRF:{r['branches']['total']}", f"BRH:{r['branches']['hit']}", 'end_of_record']
        return '\n'.join(out) + ('\n' if out else '')


def render(r):
    lines, branches, failures = (r[k] for k in ('lines', 'branches', 'failures'))
    percent = (lines['hit'] * 100 + lines['total'] // 2) // lines['total'] if lines['total'] else 100
    text = f"{r['module']:<20} lines {lines['hit']}/{lines['total']}  {percent}%   branches {branches['hit']}/{branches['total']}   failures {failures['hit']}/{failures['total']}"
    missing = [f"{r['file']}:{x['line']}" for x in r['line_hits'] if not x['hit']]
    if missing: text += '\n  uncovered: ' + ', '.join(missing)
    missing = [f"{x['function']} fails {x['failure']}" for x in r['failure_hits'] if not x['hit']]
    if missing: text += '\n  never failed: ' + ', '.join(missing)
    return text


def finish(report, options, as_json):
    records = report.records()
    for r in records:
        print(json_line(r) if as_json else render(r))
    if options.coverage_out:
        Path(options.coverage_out).write_text(report.lcov(), encoding='utf-8', newline='')
    total = records[-1]['lines']
    return below(total['hit'], total['total'], options.coverage_min)


def attach(it):
    """Index original source identities, then wrap just this interpreter's execution."""
    if hasattr(it, 'coverage_report'):
        return it.coverage_report
    report = it.coverage_report = Report()
    line_nodes, before, after_eval, after_left, heads = {}, {}, {}, {}, {}

    def add_event(table, node, action):
        table.setdefault(id(node), []).append(action)

    def index(module, file, root, scope, source_file=None, place=None):
        m = report.module(module, file, source_file, place)
        def branch(node, kind, outcomes, event, test):
            ts = tokens(node) if not isinstance(node, Token) else [node]
            pos = ts[0]
            for outcome in outcomes: m['branches'].setdefault((pos.line, pos.col, kind, outcome), False)
            def hit(value):
                outcome = test(value)
                if outcome is not None:
                    m['branches'][pos.line, pos.col, kind, outcome] = True
                    report.trial_keys.add(f'b:{module}:{pos.line}:{pos.col}:{kind}:{outcome}')
            add_event(event[0], event[1], hit)
        def walk(node, active=False, owner='', quiet=False):
            if isinstance(node, Token):
                if active and node.kind == 'STR' and '${' in node.text:
                    from interpreter.link import segments
                    from checker.typer import Typer
                    from checker import check
                    parsed = getattr(node, 'interp_trees', {})
                    for hole, src in enumerate(segments(node.text[1:-1])):
                        if (hole, src) not in parsed:
                            parsed[hole, src] = check.elaborate_captures(it.rec.parse(Typer.hole_tokens(node,hole,src),'expr'),it.file)
                        walk(parsed[hole, src], True, owner)
                    node.interp_trees = parsed
                return
            n = name(node)
            if n is None or n in RULES['excluded']: return
            ks = children(node)
            if n in ('classDecl', 'enumDecl', 'mixinDecl'):
                owner = next((t.text for t in tree.direct_tokens(node) if t.kind == 'UPPER'), '')
            if n in ('funcHead','methodHead'):
                clause = find(node, 'failureClause')
                if clause is not None:
                    nm = it.func_name(node).split('@')[0]
                    label = f'{owner}.{nm}' if owner else nm
                    entries = []
                    for ref in (c for c in children(clause) if name(c) == 'typeRef'):
                        raw = ''.join(t.text for t in tokens(ref))
                        display = raw.split('@')[0]
                        identity = scope.get(display, raw)
                        info = it.errors.get(identity)
                        if info is not None: identity = info.identity or info.code
                        m['failures'].setdefault((label,display),False)
                        entries.append((identity,label,display))
                    heads[id(node)] = (m,entries,module)
            active = active or n in RULES['roots']
            if active and not quiet and n in RULES['lines']:
                ts = tokens(node)
                if ts:
                    m['lines'].setdefault(ts[0].line, False)
                    line_nodes[id(node)] = (m, ts[0].line, module)
            if active:
                if n in ('ifStmt','ifExpr'):
                    for i,k in enumerate(ks):
                        if isinstance(k,Token) and k.text == 'if':
                            cond = ks[i+1]
                            branch(cond,'if',(0,1),(after_eval,cond),lambda v: 0 if v else 1)
                elif n in ('coalesceExpr','outcomeExpr') and len(ks)>1:
                    words = [k.text for k in ks if isinstance(k,Token)]
                    kind = 'coalesce' if n=='coalesceExpr' else 'catch' if words[0]=='catch' else 'or-fail' if words[1]=='fail' else 'or-recover'
                    optional = kind=='coalesce' or kind=='or-fail' and len(ks)==4
                    branch(ks[1],kind,(0,1),(after_eval if optional else after_left,ks[0]),lambda v, optional=optional: int(v is None if optional else isinstance(v,Failure)))
                elif n=='matchArm':
                    guard = next((k for k in ks if name(k)=='expr'),None) if any(isinstance(k,Token) and k.text=='when' for k in ks) else None
                    branch(node,'match',(0,), (before,ks[-1]),lambda _: 0)
                    if guard is not None: branch(node,'match',(1,), (after_eval,guard),lambda v: None if v else 1)
            if n == 'matchArm':
                # an arm's line is hit when its body runs, not when its pattern is tested (D-909)
                guard = next((k for k in ks if name(k)=='expr'),None) if any(isinstance(k,Token) and k.text=='when' for k in ks) else None
                for child in ks: walk(child,active,owner,quiet or not (child is ks[-1] or child is guard))
            else:
                for child in ks: walk(child,active,owner,quiet)
        walk(root)

    if it.link:
        for key, lm in it.link.modules.items():
            if key == 'fortis' or key.startswith('fortis.'): continue
            # T3 marks modules in the package tests directory; recognise the path as well.
            package_dir = getattr(lm.package, 'directory', getattr(lm.package, 'dir', None))
            if package_dir and Path(lm.file).relative_to(package_dir).parts[0] == 'tests': continue
            label = key if lm.package is not None else Path(it.file).stem
            index(label, shown_path(lm.file, package_dir), lm.tree, lm.scope, str(Path(lm.file).resolve()), (getattr(lm, 'origins', None), getattr(lm, 'source_lines', 0)))
    else:
        index(Path(it.file).stem, it.file, it.module, {}, getattr(it,'coverage_source_path',None), (it.module_origins.get(it.module_key), getattr(it, 'module_source_lines', 0)))

    def reach(node):
        entry = line_nodes.get(id(node))
        if entry:
            entry[0]['lines'][entry[1]] = True
            report.trial_keys.add(f'l:{entry[2]}:{entry[1]}')
        for event in before.get(id(node), ()): event(None)

    # Each wrapper names its method's parameters: a call forwarded through `*args` goes through C on Python 3.12,
    # which spends the interpreter's fixed C recursion budget at every evaluation step, so instrumented code once
    # ran out of it some tens of activations deep, short of LR 10.8's 2,000 (X-1299)
    def wrapped(method):
        original = getattr(it,method)
        events = after_left if method=='eval_left' else after_eval if method=='eval' else {}
        if method=='run_block':
            def wrap(node,env,scope=None):
                reach(node)
                value = original(node,env,scope)
                for event in events.get(id(node), ()): event(value)
                return value
        else:
            def wrap(node,env):
                reach(node)
                value = original(node,env)
                for event in events.get(id(node), ()): event(value)
                return value
        return wrap
    for method in ('eval','run_statement','run_block','eval_left'):
        setattr(it,method,wrapped(method))

    def escaped(head, value):
        if isinstance(value,Failure) and id(head) in heads:
            m, entries, module = heads[id(head)]
            for identity,label,display in entries:
                if value.identity == identity or not value.identity and value.code == identity:
                    m['failures'][label,display] = True
                    report.trial_keys.add(f'f:{module}:{label}:{display}')
        return value
    original_call, original_future = it.call, it.run_future
    def call(head,body,args,self_value,aspects=None):
        return escaped(head,original_call(head,body,args,self_value,aspects))
    def future(fut):
        return escaped(fut.head,original_future(fut))
    it.call, it.run_future = call, future
    return report
