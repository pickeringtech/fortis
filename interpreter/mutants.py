"""Mutation testing: `fortis test --mutants TARGET` (R29; X-852, X-853, X-854).

A mutant is the program with one small change: one operator, one constant, or one call statement removed, from the
fixed table in reference/mutants.json, which `fortisc test --mutants` reads too. Each mutant is checked and tested
by running this command's own `test` on a copy of the package, so the mutant meets the same checker and the same
runner as the program. A mutant is killed when a test fails or errors, survives when every test passes,
is stillborn when the checker refuses it (it is discarded), has no coverage when its line never runs under the
tests (it is not run), and times out when it runs longer than twenty times the unmutated run plus two minutes, a
backstop behind the step allowance (D-1069).
"""
import json
import os
import queue
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path


def record_line(r: dict) -> str:
    """A `mutant` or `mutation-summary` record's line as `--format json` writes it: compact, keys sorted and each
    character as itself, the bytes `fortisc test --mutants` writes (D-2471)."""
    import diagnostics
    return diagnostics.record_json(r)


ROOT = Path(__file__).resolve().parents[1]
TABLE = json.loads((ROOT / 'reference' / 'mutants.json').read_text(encoding='utf-8'))
EXCLUDED = frozenset(TABLE['excluded'])
ROOTS = frozenset(TABLE['roots'])
ORDER = {name: i for i, name in enumerate(TABLE['operator_order'])}
LAYOUT = ('NEWLINE', 'NL', 'EOF')
# u128: an integer constant whose successor does not fit is left alone, as fortisc leaves it
INT_LIMIT = (1 << 128) - 1
# test options that make no sense on every mutant: coverage is measured once, before the mutants run
REFUSED = ('--coverage', '--coverage-min', '--coverage-out', '--fuzz', '--replay', '--corpus', '--budget',
           '--update-snapshots')
# a mutant's whole test run may take twice the steps the unmutated run took, plus this margin (X-870)
MUTANT_STEP_MARGIN = 10_000
# a mutant's wall-clock backstop: this many times the unmutated run, plus the margin (D-1069)
MUTANT_TIME_FACTOR = 20
MUTANT_TIME_MARGIN_MS = 120_000
VALUED = ('--test', '--case', '--seed', '--cases', '--shrink-budget', '--lint-level', '--lint', '--api-baseline',
          '--budget', '--corpus', '--replay', '--coverage-min', '--coverage-out')
JOBS = 8


# ---------- enumeration ----------

def _name(n):
    return n[0] if isinstance(n, tuple) else None


def _kids(n):
    return n[1] if isinstance(n, tuple) else []


def _tok(n, text=None):
    return not isinstance(n, tuple) and n is not None and (text is None or n.text == text)


def _tokens(n):
    if not isinstance(n, tuple):
        return [] if n.kind in LAYOUT else [n]
    out = []
    for k in n[1]:
        out.extend(_tokens(k))
    return out


def render(tokens, replace=None, new=''):
    """Tokens as one line of text: one space where the source had a gap, `replace` written as `new`."""
    out, prev = [], None
    for t in tokens:
        if prev is not None and not (t.line == prev.line and t.col == prev.col + len(prev.text) and '\n' not in prev.text):
            out.append(' ')
        out.append(new if t is replace else t.text)
        prev = t
    return ''.join(out).strip(' ')


def integer(text):
    """The value of an INT token (decimal, 0x, 0o, 0b, with `_` separators)."""
    digits = text.replace('_', '')
    base = {'x': 16, 'o': 8, 'b': 2}.get(digits[1:2].lower(), 10) if digits[:1] == '0' and len(digits) > 1 else 10
    return int(digits[2:] if base != 10 else digits, base)


def _strip(n):
    while isinstance(n, tuple) and len(n[1]) == 1 and isinstance(n[1][0], tuple):
        n = n[1][0]
    return n


def _is_call_postfix(p):
    ks = _kids(p)
    return _name(p) == 'postfix' and bool(ks) and (_name(ks[0]) == 'methodCall' or _tok(ks[0], '('))


def is_call(n):
    """A call whose result the statement discards: `f(x)`, `a.m(x)`, `T.of(x)`, `await f(x)`, `editable a.m(x)`."""
    n = _strip(n)
    nm, ks = _name(n), _kids(n)
    if not ks:
        return False
    if nm == 'unaryExpr' and _tok(ks[0], 'await'):
        return is_call(ks[1])
    if nm == 'postfixExpr':
        return _is_call_postfix(ks[-1])
    if nm == 'primaryExpr':
        return _name(ks[0]) == 'typeRef' and any(_tok(k, '(') for k in ks)
    if nm == 'markerExpr':
        last = ks[-1]
        return _name(last) == 'methodCall' or _tok(last, ')') or _is_call_postfix(last)
    return False


def _int_operand(n):
    n = _strip(n)
    if _name(n) == 'literal' and _kids(n)[0].kind == 'INT':
        return str(integer(_kids(n)[0].text))
    ks = _kids(n)
    if _name(n) == 'unaryExpr' and _tok(ks[0], '-'):
        inner = _strip(ks[1])
        if _name(inner) == 'literal' and _kids(inner)[0].kind == 'INT':
            return '-' + str(integer(_kids(inner)[0].text))
    return None


def _place(n):
    ts = _tokens(n)
    return bool(ts) and ts[0].text != '.' and all(t.kind == 'LOWER' or t.text in ('self', '.') for t in ts)


def boundary_hint(node):
    """Where a boundary mutant differs from the program: the operands equal. A name against an integer names the case."""
    left, right = _kids(node)[0], _kids(node)[2]
    lv, rv = _int_operand(left), _int_operand(right)
    if rv is not None and _place(left):
        return f'no test fails; add a case with {render(_tokens(left))} {rv}'
    if lv is not None and _place(right):
        return f'no test fails; add a case with {render(_tokens(right))} {lv}'
    return f'no test fails; add a case where {render(_tokens(left))} == {render(_tokens(right))}'


def _mutant(file, op, token, original, mutated, edit, hint=None):
    return dict(file=file, line=token.line, column=token.col, operator=op, original=original, mutated=mutated,
                hint=hint, edit=edit)


def _at(node, parent, file):
    """The mutants one node gives."""
    nm, ks, out = _name(node), _kids(node), []
    for op in TABLE['operators']:
        if op['rule'] != nm or ('parent' in op and _name(parent) != op['parent']):
            continue
        if op['name'] == 'statement-removal':
            removable = (_name(ks[0]) == 'exprStmt' and is_call(_kids(ks[0])[0])) or _tok(ks[0], 'report') or \
                        (_tok(ks[0], 'discard') and is_call(ks[1]))
            ts = _tokens(node)
            if removable and ts:
                text = render(ts)
                out.append(_mutant(file, op['name'], ts[0], text, '', ('remove', ts[0], ts[-1])))
            continue
        if op.get('kind') == 'INT':
            t = ks[0]
            if t.kind == 'INT' and integer(t.text) < INT_LIMIT:
                new = str(integer(t.text) + 1)
                out.append(_mutant(file, op['name'], t, t.text, new, ('replace', t, new)))
            continue
        ts = _tokens(node)
        for k in ks:
            if _tok(k) and k.text in op['tokens'] and k.kind != 'STR':
                new = op['tokens'][k.text]
                if op['name'] == 'negation' and k is not ks[0]:
                    continue
                hint = boundary_hint(node) if op.get('hint') == 'boundary' else None
                out.append(_mutant(file, op['name'], k, render(ts), render(ts, k, new), ('replace', k, new), hint))
    return out


def enumerate_source(src, file):
    """Every mutant of one module's program code, in order (line, column, operator)."""
    import lexer
    tree = grammar().parse(lexer.lex(src), 'module')
    out = []

    def visit(node, parent, active):
        nm = _name(node)
        if nm is None or nm in EXCLUDED:
            return
        active = active or nm in ROOTS
        if active:
            out.extend(_at(node, parent, file))
        for k in node[1]:
            visit(k, node, active)
    visit(tree, None, False)
    out.sort(key=lambda m: (m['line'], m['column'], ORDER[m['operator']]))
    return out


_GRAMMAR = []


def grammar():
    if not _GRAMMAR:
        import parser
        _GRAMMAR.append(parser.load_grammar(str(ROOT / 'reference' / 'grammar' / 'fortis.ebnf')))
    return _GRAMMAR[0]


def mutant_id(m):
    return f"{m['file']}:{m['line']}:{m['column']}:{m['operator']}"


def apply(src, m):
    """The mutant's source: one token replaced, or one statement removed with its line breaks kept."""
    starts = [0]
    for i, c in enumerate(src):
        if c == '\n':
            starts.append(i + 1)

    def offset(t):
        return starts[t.line - 1] + t.col - 1
    edit = m['edit']
    if edit[0] == 'remove':
        a, b = offset(edit[1]), offset(edit[2]) + len(edit[2].text)
        return src[:a] + ''.join(c for c in src[a:b] if c == '\n') + src[b:]
    t, new = edit[1], edit[2]
    a = offset(t)
    if src[a:a + len(t.text)] != t.text:
        raise ValueError(f"{m['file']}:{t.line}:{t.col}: the source does not hold {t.text!r} there")
    return src[:a] + new + src[a + len(t.text):]


def limited(mutants, limit):
    """At most `limit` mutants, spread evenly over the list (X-853)."""
    if limit is None or len(mutants) <= limit:
        return mutants
    return [mutants[i * len(mutants) // limit] for i in range(limit)]


# ---------- verdicts, records and text ----------

def classify(code, stdout, timed_out=False):
    """A mutant run's verdict from its exit status and its standard output (JSON records)."""
    if timed_out:
        return 'timeout'
    for line in stdout.splitlines():
        if line.startswith('{'):
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if isinstance(r, dict) and r.get('severity') == 'error' and r.get('code'):
                return 'stillborn'
    return 'survived' if code == 0 else 'killed'


def counts(statuses):
    c = {k: 0 for k in ('killed', 'survived', 'no-coverage', 'timeout', 'stillborn')}
    for s in statuses:
        c[s] += 1
    return c


def score(c):
    """(detected, killable): timeouts count as detected; stillborn mutants are not killable (X-854)."""
    return c['killed'] + c['timeout'], sum(c.values()) - c['stillborn']


def percent(detected, killable):
    """The score to one decimal place, rounded half up; no killable mutant is 100.0."""
    if killable == 0:
        return '100.0'
    tenths = (detected * 2000 + killable) // (2 * killable)
    return f'{tenths // 10}.{tenths % 10}'


def parse_min(value):
    """`--mutants-min N`: 0 to 100 with at most 18 decimal places, as (numerator, denominator)."""
    if not re.fullmatch(r'[0-9]+(?:\.[0-9]{0,18})?', value):
        raise ValueError('invalid --mutants-min: use 0 to 100 with at most 18 decimal places')
    whole, _, frac = value.partition('.')
    num, den = int(whole + frac), 10 ** len(frac)
    if num > 100 * den:
        raise ValueError('invalid --mutants-min: use 0 to 100')
    return num, den


def below(minimum, detected, killable):
    return minimum is not None and killable != 0 and detected * 100 * minimum[1] < minimum[0] * killable


def record(m, status):
    return dict(kind='mutant', id=mutant_id(m), file=m['file'], line=m['line'], column=m['column'],
                operator=m['operator'], original=m['original'], mutated=m['mutated'], status=status,
                hint=m['hint'] if status == 'survived' else None, rule='PROG-TST-01')


def summary(statuses):
    c = counts(statuses)
    detected, killable = score(c)
    return dict(kind='mutation-summary', mutants=len(statuses), killed=c['killed'], survived=c['survived'],
                no_coverage=c['no-coverage'], timeout=c['timeout'], stillborn=c['stillborn'],
                score=percent(detected, killable), rule='PROG-TST-01')


def describe(r):
    if r['operator'] == 'statement-removal':
        return f"removed `{r['original']}`"
    return f"`{r['original']}` -> `{r['mutated']}`"


def text(records, total):
    """The report a person reads: the totals, each survivor with its hint, and the lines no test runs."""
    parts = [f"{total['mutants']} mutants", f"{total['killed']} killed", f"{total['survived']} survived"]
    for key, label in (('no_coverage', 'no coverage'), ('timeout', 'timed out'), ('stillborn', 'stillborn')):
        if total[key]:
            parts.append(f'{total[key]} {label}')
    lines = [', '.join(parts) + f" ({total['score']}%)"]
    survivors = [r for r in records if r['status'] == 'survived']
    width = max((len(f"{r['file']}:{r['line']}") for r in survivors), default=0) + 2
    for r in survivors:
        at = '%s:%d' % (r['file'], r['line'])
        lines.append('survived: ' + at.ljust(width) + describe(r))
        if r['hint']:
            lines.append(' ' * len('survived: ') + r['hint'])
    uncovered = []
    for r in records:
        at = f"{r['file']}:{r['line']}"
        if r['status'] == 'no-coverage' and at not in uncovered:
            uncovered.append(at)
    if uncovered:
        lines.append('no coverage: ' + ', '.join(uncovered))
    return '\n'.join(lines)


# ---------- the command ----------

def options(args):
    """Take the mutation options out of `args`: ((enabled, minimum, limit), the rest). Either value option turns
    mutation testing on, as `--coverage-min` turns coverage on."""
    enabled, minimum, limit, rest = False, None, None, []
    it = iter(args)
    for a in it:
        if a == '--mutants':
            enabled = True
        elif a in ('--mutants-min', '--mutants-limit'):
            v = next(it, None)
            if v is None:
                raise ValueError(f'{a} requires a value')
            if a == '--mutants-min':
                minimum = parse_min(v)
            else:
                if not re.fullmatch(r'[0-9]{1,9}', v) or int(v) == 0:
                    raise ValueError('invalid --mutants-limit: use a whole number from 1')
                limit = int(v)
            enabled = True
        else:
            rest.append(a)
    return (enabled, minimum, limit), rest


def wanted(args):
    return any(a in ('--mutants', '--mutants-min', '--mutants-limit') for a in args)


def enclosing_package(path):
    """(package directory, the file's path relative to it) for a file under a package's src/ or tests/, else None."""
    ap = os.path.realpath(path)
    d = os.path.dirname(ap)
    while True:
        if os.path.isfile(os.path.join(d, 'project.yaml')):
            for folder in ('src', 'tests'):
                rel = os.path.relpath(ap, os.path.join(d, folder))
                if not (rel == os.pardir or rel.startswith(os.pardir + os.sep)):
                    return d, os.path.relpath(ap, d).replace(os.sep, '/')
            return None
        parent = os.path.dirname(d)
        if parent == d:
            return None
        d = parent


def layout(target):
    """What is copied and what is mutated: (package directory or None, the target inside a copy, and each
    (shown file, path inside a copy, source path) to mutate). Program code is a package's src/; tests/ is test code."""
    if os.path.isdir(target):
        pkg = os.path.realpath(target)
        files = []
        src = os.path.join(pkg, 'src')
        for base, dirs, names in os.walk(src):
            dirs.sort()
            for f in sorted(names):
                if f.endswith('.ft'):
                    rel = os.path.relpath(os.path.join(base, f), pkg).replace(os.sep, '/')
                    files.append((rel, rel, os.path.join(base, f)))
        return pkg, os.path.basename(pkg), sorted(files)
    enc = enclosing_package(target)
    if enc is not None:
        pkg, rel = enc
        files = [] if rel.startswith('tests/') else [(rel, rel, os.path.realpath(target))]
        return pkg, f'{os.path.basename(pkg)}/{rel}', files   # as shown, with `/` on every host (D-2200)
    name = os.path.basename(target)
    return None, name, [(target, name, os.path.realpath(target))]


def served_folders(sources):
    """The entries beside project.yaml, or the file, that hold a folder an application serves (`files:`, X-1366): copied,
    since a link is never served."""
    from checker import heads
    found = set()
    for path in sources:
        with open(path, encoding='utf-8', errors='replace') as f:
            found.add(heads.served_folder(f.read()))
    return found - {None}


def workspace(tmp, i, pkg, target):
    """A private copy for one worker: the package's project.yaml, src/, tests/ and the folder its application serves
    copied, every other entry of the package linked, and the package's siblings (its dependencies) linked beside it."""
    w = os.path.join(tmp, f'w{i}')
    os.makedirs(w)
    if pkg is None:
        shutil.copyfile(target, os.path.join(w, os.path.basename(target)))
        for e in served_folders([target]):
            if os.path.isdir(os.path.join(os.path.dirname(target), e)):
                shutil.copytree(os.path.join(os.path.dirname(target), e), os.path.join(w, e), symlinks=True)
        snapshots = os.path.join(os.path.dirname(target), 'snapshots')
        if os.path.isdir(snapshots):                # a single file's snapshot files, beside it (LR 14, X-860)
            shutil.copytree(snapshots, os.path.join(w, 'snapshots'))
        return w
    parent, name = os.path.dirname(pkg), os.path.basename(pkg)
    for e in sorted(os.listdir(parent)):
        if e != name:
            try:
                os.symlink(os.path.join(parent, e), os.path.join(w, e))
            except OSError:
                pass
    copy = os.path.join(w, name)
    os.makedirs(copy)
    served = served_folders(os.path.join(base, f) for base, _, names in os.walk(os.path.join(pkg, 'src')) for f in names if f.endswith('.ft'))
    for e in sorted(os.listdir(pkg)):
        source = os.path.join(pkg, e)
        if e in ('project.yaml', 'src', 'tests'):
            (shutil.copytree if os.path.isdir(source) else shutil.copyfile)(source, os.path.join(copy, e))
        elif e in served and os.path.isdir(source):
            shutil.copytree(source, os.path.join(copy, e), symlinks=True)
        else:
            os.symlink(source, os.path.join(copy, e))
    return w


def steps_taken(stderr):
    """The steps the unmutated run took, from its standard error (`fortis-test-steps: N`, X-870); 0 when absent."""
    for line in reversed(stderr.splitlines()):
        line = line.removeprefix('record: ')
        if line.startswith('fortis-test-steps: ') and line[len('fortis-test-steps: '):].strip().isdigit():
            return int(line[len('fortis-test-steps: '):])
    return 0


def mutant_millis(base_millis):
    """The wall-clock limit of one mutant's test run, in milliseconds, from the unmutated run's: twenty times as long,
    plus two minutes. The step allowance ends a mutant that never finishes on every runner alike (X-870, X-879), so
    this is only a backstop for a run the steps cannot bound; at three times plus two seconds, a loaded machine turned
    verdicts into timeouts (D-1069)."""
    return base_millis * MUTANT_TIME_FACTOR + MUTANT_TIME_MARGIN_MS


def mutant_steps(base):
    """A mutant's whole test run may take twice the steps of the unmutated run, plus a margin (X-870)."""
    return 2 * base + MUTANT_STEP_MARGIN


def region_taken(stderr):
    """The largest region the budget does not count that the unmutated run took, from its standard error
    (`fortis-test-region: R`, X-879); 0 when absent."""
    for line in reversed(stderr.splitlines()):
        line = line.removeprefix('record: ')
        if line.startswith('fortis-test-region: ') and line[len('fortis-test-region: '):].strip().isdigit():
            return int(line[len('fortis-test-region: '):])
    return 0


def mutant_ceiling(region):
    """A mutant's ceiling for each region the budget does not count: twice the unmutated run's largest, plus the
    margin, at most the case limit (X-879). A mutant that never ends inside an implicit `equals` or an ended case's
    cleanups runs out of it quickly, on every runner alike, and is killed by the count, never by the clock."""
    from interpreter.testing import CASE_STEPS
    return min(mutant_steps(region), CASE_STEPS)


def run_env(allowance=None, ceiling=None):
    """The environment of one `test` run: `FORTIS_TEST_STEPS=count` reports the steps the run took and its largest
    region the budget does not count; a mutant's run gets its allowance in `FORTIS_TEST_ALLOWANCE`, which bounds the
    whole run, and its regions' ceiling in `FORTIS_TEST_CEILING` (X-870, X-874, X-879)."""
    env = dict(os.environ, FORTIS_TEST_STEPS='count')
    env.pop('FORTIS_TEST_ALLOWANCE', None)
    env.pop('FORTIS_TEST_CEILING', None)
    if allowance is not None:
        env['FORTIS_TEST_ALLOWANCE'] = str(allowance)
    if ceiling is not None:
        env['FORTIS_TEST_CEILING'] = str(ceiling)
    return env


def run_tests(runner, w, target, args, timeout=None, coverage=False, allowance=None, ceiling=None):
    """One `test` run in workspace `w`: (exit status or None on timeout, stdout, stderr, seconds). `allowance` and
    `ceiling` are a mutant's; None for the unmutated run (X-870, X-874, X-879)."""
    cmd = runner + ['test', target, '--format', 'json'] + (['--coverage'] if coverage else []) + args
    start = time.monotonic()
    try:
        r = subprocess.run(cmd, cwd=w, capture_output=True, text=True, timeout=timeout, env=run_env(allowance, ceiling), encoding='utf-8')
    except subprocess.TimeoutExpired as e:
        return None, e.stdout or '', e.stderr or '', time.monotonic() - start
    return r.returncode, r.stdout, r.stderr, time.monotonic() - start


def covered_lines(stdout):
    """{shown file: {line: hit}} from the coverage records of the unmutated run."""
    out = {}
    for line in stdout.splitlines():
        if line.startswith('{'):
            try:
                r = json.loads(line)
            except ValueError:
                continue
            if r.get('kind') == 'coverage' and r.get('module') != 'total':
                lines = out.setdefault(r['file'], {})
                for h in r['line_hits']:
                    lines[h['line']] = lines.get(h['line'], False) or h['hit']
    return out


def main(rest, as_json, runner=None, command='fortis test', jobs=None):
    """`fortis test --mutants TARGET [--mutants-min N] [--mutants-limit N] [test options]`: exit 0, 1 when the tests
    fail before mutation or the score is below --mutants-min, 2 for an invalid invocation."""
    runner = runner or [sys.executable, '-I', str(ROOT / 'bin' / 'fortis')]
    try:
        (_, minimum, limit), rest = options(rest)
    except ValueError as e:
        sys.stderr.write(f'{command}: {e}\n')
        return 2
    refused = next((a for a in rest if a in REFUSED or a == '--no-check'), None)
    if refused:
        sys.stderr.write(f'{command}: --mutants cannot be combined with {refused}\n')
        return 2
    targets, forwarded, it = [], [], iter(rest)
    for a in it:
        if a in VALUED:
            forwarded += [a, next(it, '')]
        elif a.startswith('--'):
            forwarded.append(a)
        else:
            targets.append(a)
    if len(targets) != 1:
        sys.stderr.write(f'{command}: --mutants takes one file or package\n')
        return 2
    target = targets[0]
    if not os.path.exists(target):
        sys.stderr.write(f'{command}: {target}: no such file or directory\n')
        return 2
    pkg, inside, files = layout(target)
    tmp = tempfile.mkdtemp(prefix='fortis-mutants-')
    try:
        sources, mutants = {}, []
        for shown, rel, path in files:
            with open(path, encoding='utf-8') as f:
                sources[rel] = f.read()
            try:
                found = enumerate_source(sources[rel], shown)
            except Exception:       # a module that does not parse: the unmutated run reports it
                found = []
            for m in found:
                m['rel'] = rel
            mutants.extend(found)
        mutants = limited(mutants, limit)
        base = workspace(tmp, 0, pkg, target)
        code, out, err, seconds = run_tests(runner, base, inside, forwarded, coverage=True)
        if code != 0:
            if as_json:
                sys.stdout.write(out)
            sys.stderr.write(err if as_json else '')
            sys.stderr.write(f'{command}: the tests do not pass before any mutation; run `{command} {target}` and fix them first\n')
            return 1
        coverage = covered_lines(out)
        # a backstop only: the step allowance ends every runaway mutant alike, so load never decides a verdict (D-1069)
        timeout = mutant_millis(int(seconds * 1000)) / 1000
        # one that never ends runs out of its steps, on every runner alike, well before the time limit (X-870)
        allowance = mutant_steps(steps_taken(err))
        ceiling = mutant_ceiling(region_taken(err))      # each region the budget does not count (X-879)
        statuses = [None] * len(mutants)
        pending = []
        for i, m in enumerate(mutants):
            # coverage names a package's module relative to the package, and a standalone module by its file name
            if coverage.get(m['rel'], {}).get(m['line']) is False:
                statuses[i] = 'no-coverage'
            else:
                pending.append(i)
        workers = min(jobs or min(JOBS, os.cpu_count() or 1), len(pending))
        spaces = queue.Queue()
        spaces.put(base)
        for k in range(1, workers):
            spaces.put(workspace(tmp, k, pkg, target))
        lock = threading.Lock()
        work = list(pending)

        def worker():
            w = spaces.get()
            while True:
                with lock:
                    if not work:
                        return
                    i = work.pop(0)
                m = mutants[i]
                path = os.path.join(w, os.path.basename(pkg), m['rel']) if pkg is not None else os.path.join(w, m['rel'])
                try:
                    # a mutant that cannot be written is no program: stillborn, as fortisc judges it
                    with open(path, 'w', encoding='utf-8', newline='') as f:
                        f.write(apply(sources[m['rel']], m))
                except (OSError, ValueError):
                    statuses[i] = 'stillborn'
                    continue
                try:
                    c, o, _, _ = run_tests(runner, w, inside, forwarded, timeout=timeout, allowance=allowance, ceiling=ceiling)
                    statuses[i] = classify(c, o, timed_out=c is None)
                finally:
                    with open(path, 'w', encoding='utf-8', newline='') as f:
                        f.write(sources[m['rel']])
        threads = [threading.Thread(target=worker) for _ in range(workers)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        statuses = [s or 'stillborn' for s in statuses]
        records =[record(m, s) for m, s in zip(mutants, statuses)]
        total = summary(statuses)
        if as_json:
            for r in records + [total]:
                print(record_line(r))
        else:
            print(text(records, total))
        c = counts(statuses)
        return 1 if below(minimum, *score(c)) else 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
