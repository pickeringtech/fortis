"""R26: compare source coverage on every accepted corpus program declaring tests.

A finite command-level check, separate from the shared cheap unit case table.
Both runners execute the same seed and case budget. Every record is validated.
The runs are independent and run at once (`--jobs N`, else the gate's FORTIS_JOBS, else every core); the rows keep
the order of the programs.
"""
import argparse
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import run
import hostcmd
import parallel
from interpreter.records import validate


def corpus():
    paths = [r['path'] for r in run.programs() if r['verdict'] in ('accept','execute') and r['stage']=='core']
    if not paths: return []
    result = hostcmd.run_batches([*hostcmd.command(ROOT/'compiler/target/release/fortisc'), 'view', '--query','tests','--json'], paths,
                                 cwd=ROOT, capture_output=True, text=True, encoding='utf-8', timeout=60)
    if result.returncode: raise RuntimeError(f'coverage discovery failed: {result.stderr[-2000:]}')
    return sorted({json.loads(line)['path'] for line in result.stdout.splitlines() if line.startswith('{')})


def records(result):
    out = []
    for line in (result.stdout + '\n' + result.stderr).splitlines():
        if not line.startswith('{'): continue
        r = json.loads(line)
        if r.get('kind') == 'coverage':
            validate(r)
            out.append(r)
    return out


def agree(a, b):
    return bool(a) and a == b


BINARIES = ('bin/fortis', 'compiler/target/release/fortisc')


def observe(path, binary, timeout=90):
    """One runner's coverage of one program: its command, exit status, coverage records and the tail of its stderr."""
    cmd=[*hostcmd.command(ROOT/binary),'test',path,'--coverage','--format','json','--seed','819','--cases','30']
    try:
        result=subprocess.run(cmd,cwd=ROOT,capture_output=True,text=True,timeout=timeout, encoding='utf-8')
        return dict(command=cmd,exit=result.returncode,coverage=records(result),stderr=result.stderr[-2000:])
    except subprocess.TimeoutExpired as e:
        return dict(command=cmd,exit='timeout',coverage=[],stderr=str(e.stderr or '')[-2000:])


def judged(path, observations):
    """The row of a program: both runners exit alike (0 or 1) and give the same, non-empty coverage."""
    a,b=observations
    ok=a['exit']==b['exit'] and a['exit'] in (0,1) and agree(a['coverage'],b['coverage'])
    return dict(path=path,ok=ok,observations=observations)


def compare(path, timeout=90):
    return judged(path, [observe(path, binary, timeout) for binary in BINARIES])


def timed(task, deadline):
    """A run of main's: a runner's run of a program, (path, binary), with its share of what is left before the
    deadline, or the command contract, ('contract', None); None when the deadline has passed before it starts."""
    path, binary = task
    remaining=deadline-time.monotonic()
    if binary is None:
        if remaining<4: return None
        try: return command_contract(min(90,remaining/4))
        except subprocess.TimeoutExpired as e: return dict(path='coverage CLI contract',ok=False,error=str(e))
    if remaining<2: return None
    return observe(path,binary,min(90,remaining/2))


def lcov_errors(text):
    """Validate the emitted lcov subset, including its counts and unique source sites."""
    errors, files, current = [], set(), None
    for line in text.splitlines():
        if line == 'TN:':
            if current is not None: errors.append('missing end_of_record')
            current = dict(lines={},branches={},totals={})
        elif current is None: errors.append('record must start with TN:')
        elif line == 'end_of_record':
            if 'file' not in current: errors.append('missing SF')
            expected=dict(LF=len(current['lines']),LH=sum(current['lines'].values()),BRF=len(current['branches']),BRH=sum(current['branches'].values()))
            if current['totals'] != expected: errors.append('incorrect totals')
            current=None
        else:
            key,sep,value=line.partition(':')
            try:
                if key=='SF':
                    if not value or value in files or 'file' in current: errors.append('duplicate or empty SF')
                    files.add(value);current['file']=value
                elif key in ('DA','BRDA'):
                    nums=tuple(int(x) for x in value.split(','))
                    if len(nums)!=(2 if key=='DA' else 4) or nums[0]<1 or min(nums)<0 or nums[-1] not in (0,1): raise ValueError()
                    dest=current['lines' if key=='DA' else 'branches']
                    if nums[:-1] in dest: errors.append('duplicate source site')
                    dest[nums[:-1]]=nums[-1]
                elif key in ('LF','LH','BRF','BRH'):
                    if key in current['totals']: errors.append('duplicate total')
                    current['totals'][key]=int(value)
                else: errors.append('unexpected lcov field '+key)
            except ValueError: errors.append('malformed '+key)
    if current is not None: errors.append('missing end_of_record')
    if not files: errors.append('no source records')
    return errors


def command_contract(timeout=90):
    rows=[]
    with tempfile.TemporaryDirectory(prefix='fortis-coverage-') as tmp:
        for binary in ('bin/fortis','compiler/target/release/fortisc'):
            for minimum, expected in ((0,0),(100,1)):
                path=Path(tmp)/'cover.lcov'
                cmd=[*hostcmd.command(ROOT/binary),'test','conformance/programs/exec_test_coverage.ft','--coverage-min',str(minimum),'--coverage-out',str(path),'--format','json','--cases','30','--seed','819']
                result=subprocess.run(cmd,cwd=ROOT,capture_output=True,text=True,timeout=timeout, encoding='utf-8')
                rs=records(result)
                errors=lcov_errors(path.read_text(encoding='utf-8')) if path.exists() else ['no lcov file']
                ok=result.returncode==expected and bool(rs) and not errors
                rows.append(dict(command=cmd,exit=result.returncode,ok=ok,errors=errors,coverage=rs))
    return dict(path='coverage CLI thresholds and lcov',ok=all(r['ok'] for r in rows) and agree(rows[0]['coverage'],rows[2]['coverage']),observations=rows)


def main(argv=None):
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('paths',nargs='*')
    ap.add_argument('--json',type=Path,default=ROOT/'build/test-coverage.json')
    ap.add_argument('--seconds',type=int,default=600)
    ap.add_argument('--jobs',help='runs at once (default: the gate\'s FORTIS_JOBS, else every core)')
    args=ap.parse_args(argv)
    jobs=parallel.jobs(['--jobs',args.jobs] if args.jobs else [])
    deadline=time.monotonic()+args.seconds
    rows=[]
    paths=args.paths or corpus() + ['conformance/testing/acme.coverage']
    # every runner's run of every program, and the command contract, at once; each run's deadline is taken when it
    # starts, as when they ran one after another, and the rows are read in the order of the programs
    tasks=[(path,binary) for path in paths for binary in BINARIES]+[('contract',None)]
    results=parallel.ordered(lambda task: timed(task,deadline),tasks,jobs)
    stopped=False
    for path in paths:
        observations=[next(results),next(results)]
        if any(o is None for o in observations):
            rows.append(dict(path=path,ok=False,error='coverage comparison deadline passed'));stopped=True;break
        row=judged(path,observations);rows.append(row)
        print(('PASS' if row['ok'] else 'FAIL')+' '+path,flush=True)
    contract=None if stopped else next(results)
    results.close()
    if contract is None: rows.append(dict(path='coverage CLI contract',ok=False,error='deadline passed'))
    else: rows.append(contract)
    ok=bool(rows) and all(r['ok'] for r in rows)
    args.json.parent.mkdir(parents=True,exist_ok=True)
    args.json.write_text(json.dumps(dict(ok=ok,rows=rows),indent=2)+'\n', encoding='utf-8', newline='')
    print(f"coverage agreement: {'PASS' if ok else 'FAIL'} ({sum(r['ok'] for r in rows)}/{len(rows)})")
    return 0 if ok else 1

if __name__=='__main__': raise SystemExit(main())
