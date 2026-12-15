"""Interpreter adapter for the versioned property protocol (LR 14)."""
import json
import os
import shlex
import sys
from pathlib import Path
from types import SimpleNamespace
from interpreter import testing_protocol as p


# The execution budget of a test case (14.3, X-870): one step for each call of a function, method, closure or cleanup
# written in the program and for each pass of a loop written in it; the same unit and limit on every runner.
CASE_STEPS = 5_000_000


def number(v):
    """A step count from the environment: one or more ASCII digits, as the native and VM runners read it; `+300`,
    `-1`, ` 30` or non-ASCII digits are no number (X-870). A value too large for 64 bits is the largest."""
    if not v or not v.isascii() or not v.isdigit():
        return None
    return min(int(v), 2**64 - 1)


class Steps:
    """The steps this process's test cases took, and the whole run's allowance (X-870, X-874). `FORTIS_TEST_STEPS`:
    `count` reports the total on standard error (`fortis-test-steps: N`); a number is the most steps the whole run may
    take, shared by its cases, bounds the regions' ceilings as tightly, and reports too. `FORTIS_TEST_ALLOWANCE`, which
    a mutation run sets for each mutant, is the most steps the whole run may take and nothing else: the regions'
    ceilings stay the case limit, so an implicit call or an ended case's cleanups are bounded as in the unchanged run."""
    def __init__(self, env=None, allowance=None, cap=None):
        if env is None and allowance is None and cap is None:
            env, allowance = os.environ.get('FORTIS_TEST_STEPS'), os.environ.get('FORTIS_TEST_ALLOWANCE')
            cap = os.environ.get('FORTIS_TEST_CEILING')
        self.cap = number(cap)      # a mutant's ceiling of the regions the budget does not count (X-879)
        self.region = 0             # the largest such region the run took, reported (X-879)
        self.reporting = bool(env)
        self.left = self.bound = number(env)
        if number(allowance) is not None:
            self.left = number(allowance)
        self.used = 0

    def budget(self):
        return CASE_STEPS if self.left is None else min(CASE_STEPS, self.left)

    def ceiling(self):
        """The ceiling of a region the case's budget does not count (X-873): the steps inside one implicit `equals` or
        `compare`, and the cleanups an ended case runs. The case limit, or a numeric `FORTIS_TEST_STEPS` when less; a
        mutant's `FORTIS_TEST_ALLOWANCE` leaves it alone (X-874), and its `FORTIS_TEST_CEILING` bounds it (X-879)."""
        return min([CASE_STEPS] + [n for n in (self.bound, self.cap) if n is not None])

    def ended_region(self, used):
        """One region the budget does not count ended, having taken `used` steps: an outermost implicit call, or the
        cleanups of an ended case. The largest is reported (X-879)."""
        self.region = max(self.region, used)

    def spend(self, budget, remaining):
        n = budget - max(remaining or 0, 0)
        self.used += n
        if self.left is not None:
            self.left -= n

    def report(self):
        if self.reporting:
            sys.stderr.write(f'fortis-test-steps: {self.used}\n')
            sys.stderr.write(f'fortis-test-region: {self.region}\n')
            sys.stderr.flush()


STEPS = Steps()


def options(args=(), command='fortis test'):
    o = SimpleNamespace(test=None, case=None, seed=None, cases=100, shrink_budget=2000,
                        fuzz=False, budget=10000, corpus=None, replay=None, command=command,
                        coverage=False, coverage_min=None, coverage_out=None, update_snapshots=False, env=[])
    remaining = []
    it = iter(args)
    for arg in it:
        if arg == '--coverage':
            o.coverage = True
        elif arg in ('--coverage-min', '--coverage-out'):
            value = next(it, None)
            if value is None: raise ValueError(f'{arg} requires a value')
            if arg == '--coverage-min':
                from decimal import Decimal
                import re
                if not re.fullmatch(r"[0-9]+(?:\.[0-9]{0,18})?", value): raise ValueError("invalid --coverage-min")
                try: value = Decimal(value)
                except Exception: raise ValueError('invalid --coverage-min') from None
                if not value.is_finite() or not 0 <= value <= 100: raise ValueError('invalid --coverage-min')
                o.coverage_min = value
            else: o.coverage_out = value
            o.coverage = True
        elif arg == '--fuzz':
            o.fuzz = True
        elif arg == '--update-snapshots':
            o.update_snapshots = True
        elif arg == '--env':
            # a variable every test's Environment passes on, as a secret (LR 14; X-1407)
            # a name of ASCII letters, digits and `_`, not starting with a digit, as fortisc takes (env_name)
            name = next(it, None)
            if not name or not name.isascii() or name[0].isdigit() or not all(c.isalnum() or c == '_' for c in name):
                raise ValueError('--env takes a variable\'s name (ASCII letters, digits and `_`, not starting with a digit)')
            o.env.append(name)
        elif arg in ('--test', '--case', '--seed', '--cases', '--budget', '--shrink-budget', '--corpus', '--replay'):
            value = next(it, None)
            if value is None:
                raise ValueError(f'{arg} requires a value')
            key = arg[2:].replace('-', '_')
            if key in ('seed', 'cases', 'budget', 'shrink_budget'):
                value = int(value)
                if value < 0 or key in ('cases', 'budget') and value == 0 or key == 'seed' and value > p.MASK:
                    raise ValueError(f'invalid {arg}')
            setattr(o, key, value)
        else:
            remaining.append(arg)
    return o, remaining


def result(title, case, status, evidence):
    return dict(kind='test-result', test=title, case=case, status=status, evidence=evidence, rule='LANG-14-02')


def error(title, case, why):
    return result(title, case, 'error', dict(actual=why, expected='a valid property input', line=0))


def selection_reason(reason=None):
    if reason and reason.startswith('E-LIM-005'):
        return 'E-LIM-005: saved input exceeds reader budget (1048576 bytes, 128 nesting levels)'
    return 'no selected test or valid saved property'


def saved(title, domain, inputs):
    return dict(protocol=p.VERSION, test=title, domain=domain, inputs=inputs)


def read_replay(path):
    path = Path(path)
    if path.stat().st_size > 1 << 20:
        raise ValueError('E-LIM-005: saved input exceeds 1048576 bytes')
    def pairs(xs):
        out = {}
        for k, v in xs:
            if k in out:
                raise ValueError('duplicate replay key')
            out[k] = v
        return out
    try:
        value = json.loads(path.read_text(encoding='utf-8'), object_pairs_hook=pairs)
    except RecursionError:
        raise ValueError('E-LIM-005: JSON nesting exceeds 128 levels') from None
    pending = [(value, 0)]
    while pending:
        item, depth = pending.pop()
        if type(item) in (dict, list):
            depth += 1
            if depth > 128:
                raise ValueError('E-LIM-005: JSON nesting exceeds 128 levels')
            pending.extend((x, depth) for x in (item.values() if type(item) is dict else item))
    return value


def replay_input(j, title, domain):
    if type(j) is not dict or type(j.get('protocol')) is not int or j.get('protocol') != p.VERSION:
        raise ValueError('unsupported replay protocol')
    if j.get('test') != title or json.dumps(j.get('domain'), sort_keys=True) != json.dumps(domain, sort_keys=True):
        raise ValueError('saved property or parameter domains do not match')
    v = j.get('inputs', j.get('minimal'))
    if not p.valid(domain, v) or p.value_size(domain,v)>p.MAX_SIZE:
        raise ValueError("saved inputs do not fit the property's parameters")
    return v


def slug(title):
    text = ''.join(c.lower() if c.isascii() and c.isalnum() else '-' for c in title)
    return '-'.join(x for x in text.split('-') if x)[:40] + f'-{p.fnv(title) & 0xffffffff:08x}'


def mutate(d, v, rng):
    k = d['kind']
    if k == 'int':
        x, lo, hi = p.integer(v), int(d['lo']), int(d['hi'])
        action = rng.between(0, 6)
        if action == 4:
            n = [lo, hi, 0, -1, 1][rng.between(0, 4)]
        elif action == 6:
            n = rng.between(min(max(lo, -1000000), hi), max(min(hi, 1000000), lo))
        else:
            n = {0: x + 1, 1: x - 1, 2: x * 2, 3: abs(x) // 2 * (-1 if x < 0 else 1), 5: -x}[action]
        out = p.wire_int(max(lo, min(hi, n)))
    elif k in ('record', 'class'):
        out = dict(v)
        if d['fields']:
            name, t = d['fields'][rng.between(0, len(d['fields']) - 1)]
            out[name] = mutate(t, v[name], rng)
    elif k in ('list', 'set'):
        out = list(v)
        action = rng.between(0, 3)
        if action == 0 or not out:
            if p.inhabited(d['item']):
                x = p.generate(d['item'], rng)
                out.insert(rng.between(0, len(out)), x)
        else:
            at = rng.between(0, len(out) - 1)
            if action == 1:
                out.pop(at)
            elif action == 2:
                out.insert(at, out[at])
            else:
                out[at] = mutate(d['item'], out[at], rng)
    elif k == 'newtype':
        out = mutate(d['value'], v, rng)
    else:
        out = p.generate(d, rng)
    return out if p.valid(d, out) and p.value_size(d,out)<=p.MAX_SIZE else v


def property_run(title, domain, o, execute):
    if o.replay:
        try:
            s, ev, _ = execute(replay_input(read_replay(o.replay), title, domain), False)
            return [result(title, 'replay', s, ev)]
        except (OSError, ValueError) as e:
            return [error(title, 'replay', str(e))]
    seed = o.seed if o.seed is not None else p.fnv(title)
    mode = 'fuzz' if o.fuzz else 'generated'
    count = o.budget if o.fuzz else o.cases
    ran, covered, corpus = 0, set(), []
    directory = Path(o.corpus or '.fortis/fuzz') / slug(title) if o.corpus or o.fuzz else None
    if o.fuzz and directory and directory.is_dir():
        for path in sorted(directory.glob('*.json')):
            try:
                v = replay_input(read_replay(path), title, domain)
                s, _, cov = execute(v, True)
                if s == 'pass' and not cov <= covered:
                    covered |= cov
                    corpus.append((v, cov))
            except (OSError, ValueError):
                continue
    for k in range(count):
        case = f'{"fuzz" if o.fuzz else "case"} {k + 1}'
        if o.case and o.case != case:
            continue
        rng = p.Rng(p.case_seed(seed, k))
        if o.fuzz and corpus and rng.between(0, 9) != 0:
            v = mutate(domain, corpus[rng.between(0, len(corpus) - 1)][0], rng)
        else:
            v = p.generate(domain, rng)
        s, ev, cov = execute(v, False)
        ran += 1
        if s != 'pass':
            records = [result(title, case, s, ev)]
            reduced = p.minimise(domain, v, lambda v: execute(v, True)[:2], o.shrink_budget)
            replay = f'{o.command} --test {quote(title)} --seed {seed} --cases {max(o.cases,k+1)} --case {quote(case)} --shrink-budget {o.shrink_budget}'
            if o.fuzz:
                target = (directory or Path('.fortis/fuzz') / slug(title)) / 'failures'
                body = json.dumps(saved(title, domain, reduced['minimal']), sort_keys=True, ensure_ascii=False)
                path = target / f'{p.fnv(body):016x}.json'
                try:
                    target.mkdir(parents=True, exist_ok=True)
                    path.write_text(body + '\n', encoding='utf-8', newline='')
                except OSError as e:
                    records.append(error(title, case, f'cannot save failure: {e}'))
                replay = f'{o.command} --replay {quote(path.as_posix())}'   # `/` on every host (D-2200)
            records.append(dict(kind='property-failure', protocol=p.VERSION, domain=domain, test=title,
                                mode=mode, seed=str(seed), case=case, original=v, inputs=reduced['minimal'],
                                replay=replay, rule='PROG-TST-02', **reduced))
            return records
        if o.fuzz and (not cov <= covered or not corpus):
            covered |= cov
            corpus.append((v, cov))
    if not ran:
        return []
    if o.fuzz:
        corpus.sort(key=lambda x: len(json.dumps(x[0], sort_keys=True, ensure_ascii=False)))
        have, kept = set(), []
        for v, cov in corpus:
            if not kept or not cov <= have:
                have |= cov
                kept.append(v)
        if directory:
            try:
                directory.mkdir(parents=True, exist_ok=True)
                names = set()
                for v in kept:
                    body = json.dumps(saved(title, domain, v), sort_keys=True, ensure_ascii=False)
                    name = f'{p.fnv(body):016x}.json'
                    names.add(name)
                    (directory / name).write_text(body, encoding='utf-8', newline='')
                for path in directory.glob('*.json'):
                    if path.name not in names:
                        path.unlink()
            except OSError as e:
                return [error(title, 'fuzz', f'cannot save corpus: {e}')]
        return [result(title, 'fuzz', 'pass', dict(executions=ran, corpus=len(kept), branches=len(covered), backend='interpreter'))]
    return [result(title, o.case or f'{ran} cases', 'pass', dict(cases=ran, seed=str(seed)))]


def quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


def decode(it, d, v):
    from interpreter.values import ListVal, Instance, EnumValue, VOID
    from interpreter import intrinsics, numeric
    from interpreter.eval import Scalar
    k = d['kind']
    if k == 'int':
        n = p.integer(v)
        rep = d.get('representation')
        if rep == 'Decimal': return numeric.Dec.make(n < 0, abs(n), 0)
        if rep == 'Duration': return numeric.Dur.make(n)
        if rep == 'Timestamp': return intrinsics.TimestampVal(n)
        if rep == 'Scalar': return Scalar(chr(n))
        return n
    if k == 'float':
        # the digits rounded once into the type, as native code's `parse::<f32>()` reads them (D-2133)
        return numeric.F32.of_text(v['float']) if d.get('representation') == 'Float32' else float(v['float'])
    if k == 'unit': return VOID
    if k == 'optional': return None if v is None else decode(it, d['item'], v)
    if k == 'bytes': return bytes.fromhex(v['bytes'])
    if k == 'list': return (intrinsics.ArrayVal if d.get('representation') == 'Array' else ListVal)([decode(it, d['item'], x) for x in v])
    if k == 'set':
        out = intrinsics.SetVal()
        for x in v: intrinsics.set_add(it, out, [decode(it, d['item'], x)])
        return out
    if k == 'map' and d.get('representation') == 'OrderedMap':
        out = intrinsics.OrderedMapVal()        # built by `set` in generation order, so in key order (6.7; X-1174)
        for x, y in v: intrinsics.ordered_set(it, out, decode(it, d['key'], x), decode(it, d['value'], y))
        return out
    if k == 'map':
        out = intrinsics.MapVal()
        for x, y in v: intrinsics.map_set(it, out, [decode(it, d['key'], x), decode(it, d['value'], y)])
        return out
    if k == 'tuple': return tuple(decode(it, t, x) for t, x in zip(d['items'], v['tuple']))
    if k == 'newtype': return decode(it, d['value'], v)
    if k in ('record', 'class'):
        fields = {n: decode(it, t, v[n]) for n, t in d['fields']}
        return fields if k == 'record' else Instance(it.classes[runtime_name(it, d['name'])], fields)
    if k == 'enum':
        t = next(t for n, t in d['variants'] if n == v['variant'])
        return EnumValue(runtime_name(it, d['name']), v['variant'], decode(it, t, v['fields']))
    return v


def runtime_name(it, identity):
    name, _, home = identity.partition('@')
    if it.link and name in it.link.colliding:
        module = home.split('/', 1)[-1]
        return it.link.key(module, name)
    return name


def run(it, o=None, allow_empty=False):
    from interpreter.eval import CleanupAbandoned, Env, ExpectFailure, FailureSignal, ReturnSignal
    from interpreter.values import FortisError
    from interpreter.executor import DefectSignal
    o = o or options(command=f'fortis test {quote(it.file)}')[0]
    if o.coverage or o.fuzz:
        from interpreter.coverage import attach
        attach(it)
    from interpreter.snapshots import Store
    if getattr(it, 'snapshots', None) is None:
        it.snapshots = Store.for_file(getattr(it, 'file', 'main.ft'))
    it.snapshots.update = getattr(o, 'update_snapshots', False)
    passed = failed = selected = 0
    replay_title = None
    replay_error = None
    if o.replay:
        try: replay_title = read_replay(o.replay).get('test')
        except (OSError, ValueError, AttributeError) as exc: replay_error = str(exc)
    def execute(t, env, quiet=False):
        if o.fuzz: it.coverage_report.start_trial()
        it.metrics.reset()                      # each activation's registry starts empty (LR 14; D-1060, X-947)
        status, evidence = 'pass', {}
        first = len(it.reports)
        it.test_quiet = quiet
        it.frames.append(None)
        it.in_test_body = True
        it.test_label = f'test "{t["title"]}"'
        budget = STEPS.budget()
        it.test_fuel, it.test_coverage, it.test_ended = budget, None, False
        it.cleanup_left, it.test_abandoned, it.test_first = STEPS.ceiling(), False, None
        task = None
        try:
            try:
                task = it.enter_activation()    # the test's body is an activation of the task (LR 10.8)
                it.run_block(t['block'], env)
            except (FortisError, FailureSignal, CleanupAbandoned):
                # once the case has ended (an expectation failed or its budget ran out), a later failure (a cleanup's
                # closure failing as the case unwinds or returns, an abandonment) does not replace its verdict: the
                # first failure stands, as on the VM and natively (X-878)
                if it.test_first is not None:
                    raise it.test_first from None
                raise
        except ExpectFailure as e:
            status, evidence = 'fail', e.evidence
        except FailureSignal as e:
            status, evidence = 'fail', dict(actual=f'failure {e.failure.code}', expected='success', line=0)
            if hasattr(e, 'site'):
                evidence.update(line=e.site[0], column=e.site[1])
        except ReturnSignal:
            pass
        except (DefectSignal, RecursionError) as e:
            # a case that exhausts the stack ends in the stack_exhaustion defect, as any defect does: the case is an
            # error and the run goes on to the next case, as on the VM and natively (LR 10.8, 14; D-1754)
            kind = 'stack_exhaustion' if isinstance(e, RecursionError) else e.kind
            status, evidence = 'error', dict(actual=f'defect {kind}', expected='no defect', line=0)
        except FortisError as e:
            status, evidence = 'error', dict(actual=str(e), expected='the case completes within its budget' if str(e).startswith('hang:') else 'a well-formed run', line=0)
        except CleanupAbandoned:
            status, evidence = 'error', dict(actual='hang: execution budget exhausted', expected='the case completes within its budget', line=0)
        finally:
            if task is not None:
                it.leave_activation(task)
            STEPS.spend(budget, it.test_fuel)
            STEPS.ended_region(STEPS.ceiling() - max(it.cleanup_left, 0))
            it.frames.pop(); it.in_test_body = False; it.test_label = None; it.test_fuel = None; it.test_ended = False; it.test_quiet = False
            it.test_abandoned = False; it.test_first = None
        if quiet: del it.reports[first:]
        return status, evidence, set(it.coverage_report.trial_keys) if o.fuzz else set()
    for t in it.tests:
        title = t['title']
        if o.test and o.test != title or o.replay and replay_title != title:
            continue
        if t['kind'] == 'property':
            selected += 1
            domain = it.property_domains[title]
            def trial(v, quiet):
                env = Env(it.globals)
                for n, d in domain['fields']: env.declare(n, decode(it, d, v[n]))
                return execute(t, env, quiet)
            records = property_run(title, domain, o, trial)
        else:
            if o.replay: continue
            cases = [('', None)] if t['row_var'] is None else t['rows']
            records = []
            for case, row in cases:
                if o.case and o.case != case: continue
                selected += 1
                env = Env(it.globals)
                if row is not None: env.declare(t['row_var'], it.eval(row, it.globals))
                from interpreter.test_capabilities import Supplied
                seed = o.seed if o.seed is not None else p.fnv(title)
                with Supplied(it.test_capabilities.get(title, []), seed) as supplied:
                    for name, value in supplied.values.items(): env.declare(name, value)
                    s, ev, _ = execute(t, env)
                    record = result(title, case, s, ev)
                    record.update(supplied.evidence(s))
                    it.emit(record)
                passed += s == 'pass'; failed += s != 'pass'
        for r in records:
            it.emit(r)
            if r['kind'] == 'test-result':
                passed += r['status'] == 'pass'; failed += r['status'] != 'pass'
    if passed + failed == 0 and not allow_empty and (o.test or o.case or o.replay):
        it.emit(error('runner', 'selection', selection_reason(replay_error)))
        failed += 1
    it.flush_records()
    STEPS.report()
    return passed, failed
