#!/usr/bin/env python3
"""Construct, compare, reduce and replay Fortis programs (R21, X-775).

Every child has a deadline and its own process group. A campaign's deadline also
bounds reduction. Findings contain complete commands and outputs, not just codes.

A campaign judges derivations 0, 1, 2, ... of its seed, each a program and its
variants, until `--cases N` derivations are done or its deadline (`--seconds`)
ends it, whichever comes first. With `--jobs J` (or the gate's FORTIS_JOBS) J
worker processes judge derivations at once, each in a directory of its own,
and this process takes their results in derivation order: cases.jsonl, the
counts, the findings' numbers and their reductions are those of the same
derivations judged one after another, which `--jobs 1` still does here. The
gate's campaigns are a fixed number of derivations (the work one core did in
the step's budget, measured on 3 December 2026; D-2253), with the budget kept as
their deadline: a deadline that ends the campaign first ends it as before
(`budget_exhausted`), and the report says how many of the derivations ran.

Each backend that ran is judged against the construction (`Program.expected`), not only
against the others: three agreeing wrong answers are an `oracle-mismatch`. Native code is
built for one derivation in NATIVE_EVERY, for whatever the checkers, the interpreter and
the VM already show to be a finding, and for every accepted program with `--thorough`
(the tag's campaign) or in a replay; a skipped build is `native-skipped`, compared with
nothing (conformance/soundness.md).
"""
from dataclasses import asdict, dataclass, replace
import argparse
import collections
import concurrent.futures
import hashlib
import json
import multiprocessing
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import soundness_gen as gen
import hostcmd
import parallel

ROOT = Path(__file__).resolve().parents[2]
FORTISC = Path(hostcmd.executable(ROOT / 'compiler/target/release/fortisc'))  # fortisc.exe on Windows (D-2218)
BACKENDS = ('interpreter', 'vm', 'native')
# One derivation in NATIVE_EVERY builds native code whatever the checkers, the interpreter and the VM showed (its
# index a multiple of it); the others build it only when those already disagree or miss the oracle. `--thorough`
# (the tag's campaign), a replay and a single `--case` build it for every program a checker accepts.
NATIVE_EVERY = 8


@dataclass(frozen=True)
class Observation:
    status: int | None
    stdout: str = ''
    stderr: str = ''
    codes: tuple = ()
    failures: tuple = ()
    problem: str | None = None
    argv: tuple = ()
    seconds: float = 0

    @property
    def accepted(self):
        return self.status == 0 and not self.codes and self.problem is None

    def behaviour(self):
        # JSON scalar types matter: Python otherwise equates True, 1 and 1.0.
        failures = json.dumps(self.failures, sort_keys=True, separators=(',', ':'))
        return self.status, self.stdout, failures


def stop_tree(proc):
    """Stop a child started by `command` and every process below it: on POSIX its process group, which the child leads
    (`start_new_session`); on Windows, which has no process groups to signal, its tree by parent process (`taskkill
    /T`), as conformance/tools/gate.py's `run_tree` stops a step (D-2215). Never a process selected by its name."""
    if os.name == 'nt':
        subprocess.run(['taskkill', '/T', '/F', '/PID', str(proc.pid)], capture_output=True, timeout=60)
        try:
            proc.kill()
        except OSError:
            pass  # taskkill ended it already
        return
    try:
        os.killpg(proc.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass  # The child exited between its deadline and group termination.


# a child of its own: a new session (so a process group it leads) on POSIX, a new process group on Windows
OWN_GROUP = ({'creationflags': subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == 'nt' else {'start_new_session': True})


def command(argv, seconds, env=None):
    """Bound the entire child process tree; retain bytes via surrogateescape.

    Spool output so a looping compiler cannot exhaust the harness's memory.
    Oversized output is an explicit error, never silently equated after truncation.
    """
    started = time.monotonic()
    argv = tuple(map(str, argv))
    if seconds <= 0:
        return Observation(None, problem='timeout', argv=argv)
    with tempfile.TemporaryFile() as stdout, tempfile.TemporaryFile() as stderr:
        try:
            proc = subprocess.Popen(argv, cwd=ROOT, stdout=stdout, stderr=stderr, env=env, **OWN_GROUP)
        except OSError as exc:
            return Observation(None, stderr=str(exc), problem='launch-error', argv=argv)
        problem = None
        try:
            proc.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            problem = 'timeout'
            stop_tree(proc)
            proc.wait(timeout=5)
        streams = []
        for f in (stdout, stderr):
            f.seek(0)
            raw = f.read(1024 * 1024 + 1)
            if len(raw) > 1024 * 1024:
                problem = problem or 'output-limit'
            streams.append(raw[:1024 * 1024].decode('utf-8', errors='surrogateescape'))
        if proc.returncode is not None and proc.returncode < 0:
            problem = problem or 'signal'
        if any(s in ''.join(streams) for s in ('Traceback (most recent call last)', 'panicked at', 'E-INT-')):
            problem = problem or 'internal-error'
        return Observation(proc.returncode, *streams, problem=problem, argv=argv,
                           seconds=round(time.monotonic() - started, 4))


def records(text):
    found = []
    for line in text.splitlines():
        try:
            value = json.loads(line)
        except ValueError:
            continue
        if isinstance(value, dict):
            found.append(value)
    return found


def failure_value(record):
    """Only the diagnostic envelope's source location is backend metadata.

    Never erase a user payload field named file, line, trace, time or message.
    """
    return {k: v for k, v in record.items() if k not in ('site', 'file', 'line', 'column')}


def runtime(obs):
    """A backend's run as the campaign compares it: its JSON runtime records on standard error are its failures, and
    any other line there is a problem. Every backend runs in its program mode (the VM as `vm --program`, D-3040),
    which writes the program's own output on stdout and each record, a defect's too, as JSON on stderr."""
    rs = records(obs.stderr)
    failures = tuple(failure_value(r) for r in rs)
    problem = obs.problem
    other = [s for s in obs.stderr.splitlines() if s and not records(s)]
    if other:
        problem = problem or 'runtime-stderr'
    if obs.status not in (0, 1):
        problem = problem or 'runtime-error'
    if obs.status == 1 and not failures:
        problem = problem or 'refusal'
    return replace(obs, failures=failures, problem=problem)


class BudgetExpired(Exception):
    pass


class Runner:
    def __init__(self, directory, deadline, binary=FORTISC, child_seconds=20, build_seconds=60, cold_build_seconds=300,
                 thorough=False):
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=True)
        self.path = self.directory / f'soundness_{os.getpid()}.ft'
        self.executable = Path(hostcmd.executable(self.directory / 'program'))   # program.exe on Windows (D-2218)
        self.deadline = deadline
        self.binary = Path(binary).resolve()
        self.child_seconds, self.build_seconds = child_seconds, build_seconds
        # The campaign's first native build compiles the runtime crate into a cold cache, which can take far longer than
        # building a program against a warm one: it gets its own deadline, so a slow cache is never a finding (D-1068).
        self.cold_build_seconds = cold_build_seconds
        self.warm = False
        self.thorough = thorough    # native code for every program a checker accepts, not one derivation in eight

    def build_limit(self):
        """The deadline of the next native build: the cold-cache one until a build has finished."""
        return self.build_seconds if self.warm else max(self.build_seconds, self.cold_build_seconds)

    def run(self, argv, build=False):
        left = self.deadline - time.monotonic()
        if left <= 0:
            raise BudgetExpired
        limit = self.build_limit() if build else self.child_seconds
        obs = command(argv, min(left, limit), {**os.environ, 'FORTIS_TELEMETRY': 'permit-all'})
        if obs.problem == 'timeout' and left < limit:
            raise BudgetExpired
        if build and obs.problem != 'timeout':
            self.warm = True
        return obs

    def check_source(self, source, checker):
        self.path.write_text(source, encoding='utf-8', newline='')
        argv = ([sys.executable, '-I', str(ROOT / 'bin/fortis')] if checker == 'python'
                else [str(self.binary)]) + ['check', '--format', 'json', str(self.path)]
        obs = self.run(argv)
        codes = tuple(sorted({r['code'] for r in records(obs.stdout + '\n' + obs.stderr)
                              if r.get('code') and r.get('severity', 'error') == 'error'}))
        problem = obs.problem
        if obs.status not in (0, 1) or (obs.status == 1 and not codes):
            problem = problem or 'checker-error'
        return replace(obs, codes=codes, problem=problem)

    def native_wanted(self, program, checks, executions):
        """Whether to build native code after the interpreter and the VM: always when thorough; for the derivations
        NATIVE_EVERY samples; and whenever the checkers disagree or those results are already a finding, an oracle
        mismatch included, where the native result is the one that can teach something."""
        return (self.thorough or program.index % NATIVE_EVERY == 0
                or len({(o.accepted, o.codes) for o in checks.values()}) != 1 or bool(compare(program, checks, executions)))

    def judge(self, program, source=None, native=None):
        """Both checkers, then, if either accepts, the interpreter, the VM and (when `native`, or by `native_wanted`
        when it is None) native code. The executions hold only the backends that ran."""
        source = program.source() if source is None else source
        checks = {name: self.check_source(source, name) for name in ('python', 'rust')}
        executions = {}
        if any(o.accepted for o in checks.values()):
            # Attempt every backend, including when only one checker accepted.
            executions['interpreter'] = runtime(self.run(
                [sys.executable, '-I', ROOT / 'bin/fortis', 'run', '--format', 'json', self.path]))
            # the VM's program mode, as `fortis run --vm`: its `--stdout` conformance envelope writes a defect's
            # record only in its own line form, so a defect every backend raised alike was a disagreement (D-3040)
            executions['vm'] = runtime(self.run([self.binary, 'vm', '--program', self.path]))
            if not (self.native_wanted(program, checks, executions) if native is None else native):
                return checks, executions, None         # native-skipped
            self.executable.unlink(missing_ok=True)
            build = self.run([self.binary, 'build', '--format', 'json', self.path,
                              '--out', self.executable], build=True)
            if build.status != 0 or build.problem or not self.executable.is_file():
                executions['native'] = replace(build, problem=build.problem or 'build-refusal')
            else:
                executions['native'] = runtime(self.run([self.executable]))
            return checks, executions, build
        return checks, executions, None


def oracle_holds(program, obs):
    """Whether one backend's run is what the construction entails (`Program.expected`): for a valid program its exit
    status, its output and each failure's code, with the payload the construction fixes; for a variant, whose spec is
    a rejection, anything but a successful run."""
    want = program.expected()
    if want is None:
        return obs.status != 0
    if (obs.status, obs.stdout) != (want.status, want.stdout) or len(obs.failures) != len(want.failures):
        return False
    return all(f.get('code') == code and (payload is None or f.get('payload') == payload)
               for f, (code, payload) in zip(obs.failures, want.failures))


def compare(program, checks, executions):
    """The findings of one program's judgement. Only the backends that ran are compared: a native build the campaign
    skipped (`native-skipped`) is neither agreement nor disagreement."""
    findings = []
    if checks:
        if any(o.problem for o in checks.values()):
            findings.append('checker-error')
        if len({(o.accepted, o.codes) for o in checks.values()}) != 1:
            findings.append('checker-disagreement')
        if program.violation is None and any(not o.accepted for o in checks.values()):
            findings.append('valid-rejected')
        if program.violation:
            if all(o.accepted for o in checks.values()):
                findings.append('invalid-accepted')
            if any(not o.accepted and program.violation.code not in o.codes for o in checks.values()):
                findings.append('wrong-rejection')
    if executions:
        if any(o.problem for o in executions.values()):
            findings.append('backend-error')
        values = [o.behaviour() for o in executions.values()]
        if any(v != values[0] for v in values[1:]):
            findings.append('backend-disagreement')
        # three backends agreeing on a wrong answer are three wrong answers: each is judged against the construction
        if any(not oracle_holds(program, o) for o in executions.values()):
            findings.append('oracle-mismatch')
    return findings


def signature(program, checks, executions):
    """Preserve the failure category, affected implementations and diagnostic codes.

    Concrete output numbers may shrink; which implementations agree must not.
    """
    pairs = [(a, b, executions[a].behaviour() == executions[b].behaviour())
             for i, a in enumerate(executions) for b in list(executions)[i + 1:]]
    return {'findings': compare(program, checks, executions),
            'checks': {k: [v.accepted, list(v.codes), v.problem] for k, v in checks.items()},
            'backends': {k: [v.status, v.problem] for k, v in executions.items()}, 'agreement': pairs,
            'ran': [b for b in BACKENDS if b in executions],
            # every backend that ran matched the construction, so a shrink cannot trade an oracle mismatch for
            # another finding and still compare equal
            'oracle': all(oracle_holds(program, o) for o in executions.values())}


@dataclass(frozen=True)
class Reduction:
    program: gen.Program
    attempts: int
    exhausted: bool


def reduce_program(program, preserves, deadline, max_attempts=40):
    best, attempts = program, 0
    seen = {best.source()}
    while True:
        if time.monotonic() >= deadline or attempts >= max_attempts:
            return Reduction(best, attempts, True)
        changed = False
        for candidate in best.simpler():
            if time.monotonic() >= deadline or attempts >= max_attempts:
                return Reduction(best, attempts, True)
            source = candidate.source()
            if source in seen or len(source) >= len(best.source()):
                continue
            seen.add(source)
            attempts += 1
            try:
                kept = preserves(candidate)
            except BudgetExpired:
                return Reduction(best, attempts, True)
            if kept:
                best, changed = candidate, True
                break
        if not changed:
            return Reduction(best, attempts, False)


def encode_program(p):
    return asdict(p)


def decode_program(data):
    def expression(e):
        return gen.Expr(**{**e, 'children': tuple(expression(c) for c in e['children'])})
    return gen.Program(**{**data, 'expr': expression(data['expr']),
                          'violation': gen.Violation(**data['violation']) if data['violation'] else None})


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + '\n', encoding='utf-8', newline='')


def portable_path(path):
    """A path as a saved finding names it: below the checkout relative to it, and with `/` on every host (D-2200)."""
    try:
        return Path(path).relative_to(ROOT).as_posix()
    except ValueError:
        return Path(path).as_posix()


def defect_open(defect):
    register = ROOT / 'docs/delivery/defects.json'
    if not register.is_file():
        return True  # Public trees use the pinned checker-source hashes below.
    return any(r['id'] == defect and r.get('status') == 'open'
               for r in json.loads(register.read_text(encoding='utf-8'))['defects'])


def known_finding(program, sig, known):
    """Explicit reviewed signatures only; changed symptoms are new findings."""
    for row in known:
        pinned = row.get('source_sha256', {})
        if not pinned or not defect_open(row['defect']):
            continue
        if any(not (ROOT / path).is_file() or hashlib.sha256((ROOT / path).read_bytes()).hexdigest() != digest
               for path, digest in pinned.items()):
            continue
        if row['family'] == program.family and row['violation'] == (
                program.violation.name if program.violation else None) and row['signature'] == json.loads(json.dumps(sig)):
            return row['defect']
    return None


def judged(runner, program, source, native=None):
    """A program judged by both checkers and the backends: its row for cases.jsonl and its signature."""
    checks, executions, build = runner.judge(program, source, native)
    sig = signature(program, checks, executions)
    expected = program.expected()
    row = {'program': encode_program(program), 'derivation': program.derivation(), 'source': source,
           'expected': asdict(expected) if expected else None,
           'checks': {k: asdict(v) for k, v in checks.items()},
           'backends': {k: asdict(v) for k, v in executions.items()},
           'native': 'skipped' if executions and 'native' not in executions else ('ran' if executions else None),
           'build': asdict(build) if build else None, 'signature': sig}
    return row, sig


def derivation_programs(seed, index):
    """Derivation `index` of a seed: its program, then each of its variants."""
    p = gen.generate(seed, index)
    return (p, *p.variants())


def in_process(runner, seed, start, limit, deadline, replay=None, replay_source=None, native=None):
    """The campaign's events, judged here one program at a time, as the campaign always ran: ('program', p, row, sig)
    for each judged program, ('end', index) for each completed derivation, and ('expired', p) when the deadline ends
    the campaign while it judges p. It stops at the deadline, after `limit` derivations, or after one with `replay`.
    `native` is `Runner.judge`'s: True builds native code for every program a checker accepts, None lets it decide."""
    index = start
    while time.monotonic() < deadline:
        programs = (decode_program(replay['reduced']),) if replay else derivation_programs(seed, index)
        for p in programs:
            try:
                row, sig = judged(runner, p, replay_source if replay else p.source(), native)
            except BudgetExpired:
                yield ('expired', p)
                return
            yield ('program', p, row, sig)
        yield ('end', index)
        index += 1
        if replay or (limit is not None and index - start >= limit):
            return


# A worker's own state (worker_start): its Runner, in a directory of its own, and the campaign's seed.
WORKER = {}


def worker_start(directory, deadline, binary, seed, thorough=False):
    """A worker process's start: its own Runner (so its own program file and executable), and on Linux an end with
    the campaign's process, so a step stopped at its deadline leaves no worker running."""
    WORKER['runner'] = Runner(Path(directory) / f'worker-{os.getpid()}', deadline, binary, thorough=thorough)
    WORKER['seed'] = seed
    if sys.platform.startswith('linux'):
        try:
            import ctypes
            ctypes.CDLL(None, use_errno=True).prctl(1, int(signal.SIGKILL), 0, 0, 0)  # PR_SET_PDEATHSIG
        except (OSError, AttributeError):
            pass


def derive(index):
    """Derivation `index` judged in a worker: (index, [(row, sig) of each program judged, in order], how it ended:
    'complete', 'expired' (the deadline ended it during the next program) or 'not-started' (the deadline had
    passed))."""
    runner = WORKER['runner']
    if time.monotonic() >= runner.deadline:
        return index, [], 'not-started'
    done = []
    for p in derivation_programs(WORKER['seed'], index):
        try:
            done.append(judged(runner, p, p.source()))
        except BudgetExpired:
            return index, done, 'expired'
    return index, done, 'complete'


def in_workers(directory, deadline, binary, seed, start, limit, jobs, thorough=False):
    """The events of `in_process`, in the same order, with derivations judged by `jobs` worker processes at once
    (forked on Linux, spawned elsewhere: parallel.start_method). A derivation is dealt out only before the
    deadline, at most two per worker ahead of the one this process waits for; the results are taken in derivation
    order, and the campaign ends at the first derivation the deadline ended or never started."""
    context = multiprocessing.get_context(parallel.start_method())
    pool = concurrent.futures.ProcessPoolExecutor(jobs, mp_context=context, initializer=worker_start,
                                                  initargs=(str(directory), deadline, str(binary), seed, thorough))
    pending = collections.deque()
    following = start
    try:
        while True:
            while (len(pending) < 2 * jobs and (limit is None or following < start + limit)
                   and time.monotonic() < deadline):
                pending.append(pool.submit(derive, following))
                following += 1
            if not pending:
                return
            index, done, status = pending.popleft().result()
            programs = derivation_programs(seed, index)
            for p, (row, sig) in zip(programs, done):
                yield ('program', p, row, sig)
            if status == 'not-started':
                return
            if status == 'expired':
                yield ('expired', programs[len(done)])
                return
            yield ('end', index)
    finally:
        for f in pending:
            f.cancel()
        pool.shutdown(wait=True, cancel_futures=True)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--seed', type=int, default=749)
    ap.add_argument('--seconds', type=float, default=270)
    ap.add_argument('--cases', type=int, help='stop after this many construction derivations, including their variants')
    ap.add_argument('--case', type=int, help='one derivation index for seed replay')
    ap.add_argument('--out', type=Path, default=ROOT / 'build/soundness')
    ap.add_argument('--binary', type=Path, default=FORTISC)
    ap.add_argument('--replay', type=Path, help='saved finding.json, including the reduced derivation')
    ap.add_argument('--strict', action='store_true', help='known findings also fail the campaign')
    ap.add_argument('--thorough', action='store_true', help='build native code for every program a checker accepts '
                    f'(the tag\'s campaign), not for one derivation in {NATIVE_EVERY} and those whose other results '
                    'already disagree or miss the oracle')
    ap.add_argument('--jobs', help='derivations judged at once, by worker processes (default: the gate\'s FORTIS_JOBS, '
                                   'else every core); 1 judges them here, one after another')
    args = ap.parse_args(argv)
    if args.seconds <= 0 or not 0 <= args.seed < 2**64 or (args.cases is not None and args.cases <= 0) or (args.case is not None and args.case < 0):
        ap.error('positive budget/cases and unsigned 64-bit seed required')
    jobs = parallel.jobs(['--jobs', args.jobs] if args.jobs else [])
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    deadline = started + args.seconds
    revision = command(['git', 'rev-parse', 'HEAD'], 5).stdout.strip()
    known_path = ROOT / 'conformance/soundness-known.json'
    known = json.loads(known_path.read_text(encoding='utf-8')) if known_path.exists() else []
    counts, findings, unique = {}, [], {}
    report = {'version': 1, 'revision': revision, 'seed': args.seed, 'budget_seconds': args.seconds,
              'binary_sha256': hashlib.sha256(args.binary.read_bytes()).hexdigest() if args.binary.is_file() else None,
              'generator_sha256': hashlib.sha256(Path(gen.__file__).read_bytes()).hexdigest(),
              'programs': 0, 'accepted': 0, 'completed_derivations': 0, 'counts': counts,
              'thorough': args.thorough, 'native_built': 0, 'native_skipped': 0,
              'findings': findings, 'incomplete': None}
    def save():
        report['seconds'] = round(time.monotonic() - started, 3)
        report['status'] = 'FAIL' if any(not f['known'] or args.strict for f in findings) else 'PASS'
        write_json(args.out / 'report.json', report)
    with tempfile.TemporaryDirectory(prefix='fortis-soundness-') as tmp, (args.out / 'cases.jsonl').open('w', encoding='utf-8', newline='') as log:
        # this process's Runner judges the campaign with one job, and reduces its findings with any number
        runner = Runner(Path(tmp), deadline, args.binary, thorough=args.thorough)
        replay = json.loads(args.replay.read_text(encoding='utf-8')) if args.replay else None
        replay_source = None
        if replay:
            report['seed'] = replay['reduced']['seed']
            replay_source = replay.get('reduced_source') or args.replay.with_name('reduced.ft').read_text(encoding='utf-8')
        start = args.case if args.case is not None else 0
        limit = 1 if args.case is not None else args.cases
        if replay or args.case is not None or jobs <= 1:
            # a replay, of a saved finding or of one `--case`, builds native code, so a finding stays reproducible on
            # all three backends
            events = in_process(runner, args.seed, start, limit, deadline, replay, replay_source,
                                True if replay or args.case is not None else None)
        else:
            events = in_workers(Path(tmp) / 'workers', deadline, args.binary, args.seed, start, limit, jobs,
                                thorough=args.thorough)
        try:
            for event in events:
                if event[0] == 'expired':
                    p = event[1]
                    report['incomplete'] = {'index': p.index, 'violation': p.violation.name if p.violation else None}
                    report['budget_exhausted'] = True
                    break
                if event[0] == 'end':
                    report['completed_derivations'] += 1
                    print(f"case {event[1]}: {report['programs']} programs, {len(findings)} distinct findings, "
                          f"{time.monotonic() - started:.1f}s", flush=True)
                    continue
                _, p, row, sig = event
                source = row['source']
                log.write(json.dumps(row) + '\n')
                log.flush()
                report['programs'] += 1
                report['accepted'] += bool(row['backends'])
                report['native_built'] += row['native'] == 'ran'
                report['native_skipped'] += row['native'] == 'skipped'
                counts[p.family] = counts.get(p.family, 0) + 1
                if sig['findings']:
                    key = json.dumps([p.family, p.violation.name if p.violation else None, sig], sort_keys=True)
                    if key in unique:
                        unique[key]['occurrences'] += 1
                    else:
                        folder = args.out / f'finding-{len(findings):03d}'
                        folder.mkdir(parents=True, exist_ok=True)
                        # Save the original before trying reduction, even if
                        # the campaign deadline interrupts the very next child.
                        data = {**row, 'revision': revision, 'reduced': encode_program(p), 'reduced_source': source,
                                'reduction': {'attempts': 0, 'exhausted': True}}
                        replay_cmd = shlex.join(['python3', '-I', 'conformance/tools/soundness_check.py',
                                                '--replay', portable_path(folder / 'finding.json'), '--seconds', '120',
                                                '--strict', '--out', portable_path(folder / 'replay')])
                        data['reproduce'] = replay_cmd
                        write_json(folder / 'finding.json', data)
                        (folder / 'original.ft').write_text(source, encoding='utf-8', newline='')
                        (folder / 'reduced.ft').write_text(source, encoding='utf-8', newline='')
                        item = {'path': portable_path(folder / 'finding.json'), 'family': p.family,
                                'violation': p.violation.name if p.violation else None,
                                'findings': sig['findings'], 'known': known_finding(p, sig, known), 'occurrences': 1}
                        findings.append(item)
                        unique[key] = item
                        save()
                        print(f"finding: {p.family} {item['violation']} {sig['findings']} known={item['known']}", flush=True)
                        if not replay:
                            reduction_deadline = min(deadline, time.monotonic() + 20)
                            old_deadline = runner.deadline
                            runner.deadline = reduction_deadline
                            ran_native = 'native' in row['backends']

                            def preserves(q):
                                # the same backends as the finding's, so its signature can hold
                                c, e, _ = runner.judge(q, native=ran_native)
                                return signature(q, c, e) == sig
                            try:
                                reduction = reduce_program(p, preserves, reduction_deadline)
                            finally:
                                runner.deadline = old_deadline
                            data['reduced'] = encode_program(reduction.program)
                            data['reduced_source'] = reduction.program.source()
                            data['reduction'] = {'attempts': reduction.attempts, 'exhausted': reduction.exhausted}
                            write_json(folder / 'finding.json', data)
                            (folder / 'reduced.ft').write_text(reduction.program.source(), encoding='utf-8', newline='')
                report['incomplete'] = None
                save()
        finally:
            if hasattr(events, 'close'):
                events.close()       # the workers end, before the temporary directory goes
    save()
    wanted = 1 if args.case is not None or args.replay else args.cases
    if wanted and report['completed_derivations'] < wanted:
        print(f"soundness: the deadline of {args.seconds:g} s ended the campaign after {report['completed_derivations']} "
              f"of its {wanted} derivations", flush=True)
    if not report['programs']:
        report['status'] = 'FAIL'
        write_json(args.out / 'report.json', report)
    # a campaign of every family's derivations (the gate's: a time budget, or --cases at least the families) fails if
    # its deadline ended it before each family had one
    if (not args.replay and args.case is None and (args.cases is None or args.cases >= len(gen.FAMILIES))
            and report['completed_derivations'] < len(gen.FAMILIES)):
        report['status'] = 'FAIL'
        report['error'] = 'The budget ended before every construction family was tested.'
        write_json(args.out / 'report.json', report)
    print(json.dumps(report), flush=True)
    return 0 if report['status'] == 'PASS' else 1


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
