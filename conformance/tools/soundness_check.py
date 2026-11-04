#!/usr/bin/env python3
"""Construct, compare, reduce and replay Fortis programs (R21, X-775).

Every child has a deadline and its own process group. A campaign's deadline also
bounds reduction. Findings contain complete commands and outputs, not just codes.
"""
from dataclasses import asdict, dataclass, replace
import argparse
import hashlib
import json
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

ROOT = Path(__file__).resolve().parents[2]
FORTISC = ROOT / 'compiler/target/release/fortisc'
BACKENDS = ('interpreter', 'vm', 'native')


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
            proc = subprocess.Popen(argv, cwd=ROOT, stdout=stdout, stderr=stderr,
                                    start_new_session=True, env=env)
        except OSError as exc:
            return Observation(None, stderr=str(exc), problem='launch-error', argv=argv)
        problem = None
        try:
            proc.wait(timeout=seconds)
        except subprocess.TimeoutExpired:
            problem = 'timeout'
            # This is the group we created, never a process selected by its name.
            try:
                os.killpg(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass  # The child exited between its deadline and group termination.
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


def runtime(obs, vm=False):
    rs = records(obs.stderr)
    failures = tuple(failure_value(r) for r in rs)
    problem = obs.problem
    # VM's --stdout moves its human conformance envelope to stderr. JSON runtime
    # records remain intact and byte output is no longer separated by a lossy '|'.
    other = [s for s in obs.stderr.splitlines() if s and not records(s) and not
             (vm and s.startswith(('=== ', 'observed: ', 'trace: ', 'record: ', 'failure-record: ')))]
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
    def __init__(self, directory, deadline, binary=FORTISC, child_seconds=20, build_seconds=60):
        self.directory = Path(directory)
        self.directory.mkdir(parents=True, exist_ok=True)
        self.path = self.directory / f'soundness_{os.getpid()}.ft'
        self.executable = self.directory / 'program'
        self.deadline = deadline
        self.binary = Path(binary).resolve()
        self.child_seconds, self.build_seconds = child_seconds, build_seconds

    def run(self, argv, build=False):
        left = self.deadline - time.monotonic()
        if left <= 0:
            raise BudgetExpired
        limit = self.build_seconds if build else self.child_seconds
        obs = command(argv, min(left, limit), {**os.environ, 'FORTIS_TELEMETRY': 'permit-all'})
        if obs.problem == 'timeout' and left < limit:
            raise BudgetExpired
        return obs

    def check_source(self, source, checker):
        self.path.write_text(source, encoding='utf-8')
        argv = ([sys.executable, '-I', str(ROOT / 'bin/fortis')] if checker == 'python'
                else [str(self.binary)]) + ['check', '--format', 'json', str(self.path)]
        obs = self.run(argv)
        codes = tuple(sorted({r['code'] for r in records(obs.stdout + '\n' + obs.stderr)
                              if r.get('code') and r.get('severity', 'error') == 'error'}))
        problem = obs.problem
        if obs.status not in (0, 1) or (obs.status == 1 and not codes):
            problem = problem or 'checker-error'
        return replace(obs, codes=codes, problem=problem)

    def judge(self, program, source=None):
        source = program.source() if source is None else source
        checks = {name: self.check_source(source, name) for name in ('python', 'rust')}
        executions = {}
        if any(o.accepted for o in checks.values()):
            # Attempt every backend, including when only one checker accepted.
            executions['interpreter'] = runtime(self.run(
                [sys.executable, '-I', ROOT / 'bin/fortis', 'run', '--format', 'json', self.path]))
            executions['vm'] = runtime(self.run([self.binary, 'vm', '--stdout', self.path]), vm=True)
            self.executable.unlink(missing_ok=True)
            build = self.run([self.binary, 'build', '--format', 'json', self.path,
                              '--out', self.executable], build=True)
            if build.status != 0 or build.problem or not self.executable.is_file():
                executions['native'] = replace(build, problem=build.problem or 'build-refusal')
            else:
                executions['native'] = runtime(self.run([self.executable]))
            return checks, executions, build
        return checks, executions, None


def compare(program, checks, executions):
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
    return findings


def signature(program, checks, executions):
    """Preserve the failure category, affected implementations and diagnostic codes.

    Concrete output numbers may shrink; which implementations agree must not.
    """
    pairs = [(a, b, executions[a].behaviour() == executions[b].behaviour())
             for i, a in enumerate(executions) for b in list(executions)[i + 1:]]
    return {'findings': compare(program, checks, executions),
            'checks': {k: [v.accepted, list(v.codes), v.problem] for k, v in checks.items()},
            'backends': {k: [v.status, v.problem] for k, v in executions.items()}, 'agreement': pairs}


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
    path.write_text(json.dumps(value, indent=2) + '\n', encoding='utf-8')


def portable_path(path):
    try:
        return str(Path(path).relative_to(ROOT))
    except ValueError:
        return str(path)


def defect_open(defect):
    register = ROOT / 'docs/delivery/defects.json'
    if not register.is_file():
        return True  # Public trees use the pinned checker-source hashes below.
    return any(r['id'] == defect and r.get('status') == 'open'
               for r in json.loads(register.read_text())['defects'])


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
    args = ap.parse_args(argv)
    if args.seconds <= 0 or not 0 <= args.seed < 2**64 or (args.cases is not None and args.cases <= 0) or (args.case is not None and args.case < 0):
        ap.error('positive budget/cases and unsigned 64-bit seed required')
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    deadline = started + args.seconds
    revision = command(['git', 'rev-parse', 'HEAD'], 5).stdout.strip()
    known_path = ROOT / 'conformance/soundness-known.json'
    known = json.loads(known_path.read_text()) if known_path.exists() else []
    counts, findings, unique = {}, [], {}
    report = {'version': 1, 'revision': revision, 'seed': args.seed, 'budget_seconds': args.seconds,
              'binary_sha256': hashlib.sha256(args.binary.read_bytes()).hexdigest() if args.binary.is_file() else None,
              'generator_sha256': hashlib.sha256(Path(gen.__file__).read_bytes()).hexdigest(),
              'programs': 0, 'accepted': 0, 'completed_derivations': 0, 'counts': counts,
              'findings': findings, 'incomplete': None}
    def save():
        report['seconds'] = round(time.monotonic() - started, 3)
        report['status'] = 'FAIL' if any(not f['known'] or args.strict for f in findings) else 'PASS'
        write_json(args.out / 'report.json', report)
    with tempfile.TemporaryDirectory(prefix='fortis-soundness-') as tmp, (args.out / 'cases.jsonl').open('w') as log:
        runner = Runner(Path(tmp), deadline, args.binary)
        replay = json.loads(args.replay.read_text()) if args.replay else None
        if replay:
            report['seed'] = replay['reduced']['seed']
        index = args.case if args.case is not None else 0
        try:
            while time.monotonic() < deadline:
                p = decode_program(replay['reduced']) if replay else gen.generate(args.seed, index)
                programs = (p,) if replay else (p, *p.variants())
                for p in programs:
                    report['incomplete'] = {'index': p.index, 'violation': p.violation.name if p.violation else None}
                    source = (replay.get('reduced_source') or args.replay.with_name('reduced.ft').read_text()) if replay else p.source()
                    checks, executions, build = runner.judge(p, source)
                    sig = signature(p, checks, executions)
                    row = {'program': encode_program(p), 'derivation': p.derivation(), 'source': source,
                           'checks': {k: asdict(v) for k, v in checks.items()},
                           'backends': {k: asdict(v) for k, v in executions.items()},
                           'build': asdict(build) if build else None, 'signature': sig}
                    log.write(json.dumps(row) + '\n')
                    log.flush()
                    report['programs'] += 1
                    report['accepted'] += bool(executions)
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
                            (folder / 'original.ft').write_text(source)
                            (folder / 'reduced.ft').write_text(source)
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
                                def preserves(q):
                                    c, e, _ = runner.judge(q)
                                    return signature(q, c, e) == sig
                                try:
                                    reduction = reduce_program(p, preserves, reduction_deadline)
                                finally:
                                    runner.deadline = old_deadline
                                data['reduced'] = encode_program(reduction.program)
                                data['reduced_source'] = reduction.program.source()
                                data['reduction'] = {'attempts': reduction.attempts, 'exhausted': reduction.exhausted}
                                write_json(folder / 'finding.json', data)
                                (folder / 'reduced.ft').write_text(reduction.program.source())
                    report['incomplete'] = None
                    save()
                report['completed_derivations'] += 1
                print(f"case {index}: {report['programs']} programs, {len(findings)} distinct findings, "
                      f"{time.monotonic() - started:.1f}s", flush=True)
                index += 1
                if replay or args.case is not None or (args.cases and report['completed_derivations'] >= args.cases):
                    break
        except BudgetExpired:
            report['budget_exhausted'] = True
    save()
    if not report['programs']:
        report['status'] = 'FAIL'
        write_json(args.out / 'report.json', report)
    if not args.replay and args.case is None and args.cases is None and report['completed_derivations'] < len(gen.FAMILIES):
        report['status'] = 'FAIL'
        report['error'] = 'The budget ended before every construction family was tested.'
        write_json(args.out / 'report.json', report)
    print(json.dumps(report), flush=True)
    return 0 if report['status'] == 'PASS' else 1


if __name__ == '__main__':
    sys.exit(main())
