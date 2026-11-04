"""R26: compare source coverage on every accepted corpus program declaring tests.

A finite command-level check, separate from the shared cheap unit case table.
Both runners execute the same seed and case budget. Every record is validated.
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
from interpreter.records import validate


def corpus():
    paths = [r['path'] for r in run.programs() if r['verdict'] in ('accept','execute') and r['stage']=='core']
    if not paths: return []
    result = subprocess.run([str(ROOT/'compiler/target/release/fortisc'), 'view', '--query','tests','--json',*paths],
                            cwd=ROOT, capture_output=True, text=True, timeout=60)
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


def compare(path, timeout=90):
    observations = []
    for binary in ('bin/fortis','compiler/target/release/fortisc'):
        cmd=[str(ROOT/binary),'test',path,'--coverage','--format','json','--seed','819','--cases','30']
        try:
            result=subprocess.run(cmd,cwd=ROOT,capture_output=True,text=True,timeout=timeout)
            observations.append(dict(command=cmd,exit=result.returncode,coverage=records(result),stderr=result.stderr[-2000:]))
        except subprocess.TimeoutExpired as e:
            observations.append(dict(command=cmd,exit='timeout',coverage=[],stderr=str(e.stderr or '')[-2000:]))
    a,b=observations
    ok=a['exit']==b['exit'] and a['exit'] in (0,1) and agree(a['coverage'],b['coverage'])
    return dict(path=path,ok=ok,observations=observations)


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
                cmd=[str(ROOT/binary),'test','conformance/programs/exec_test_coverage.ft','--coverage-min',str(minimum),'--coverage-out',str(path),'--format','json','--cases','30','--seed','819']
                result=subprocess.run(cmd,cwd=ROOT,capture_output=True,text=True,timeout=timeout)
                rs=records(result)
                errors=lcov_errors(path.read_text()) if path.exists() else ['no lcov file']
                ok=result.returncode==expected and bool(rs) and not errors
                rows.append(dict(command=cmd,exit=result.returncode,ok=ok,errors=errors,coverage=rs))
    return dict(path='coverage CLI thresholds and lcov',ok=all(r['ok'] for r in rows) and agree(rows[0]['coverage'],rows[2]['coverage']),observations=rows)


def main(argv=None):
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument('paths',nargs='*')
    ap.add_argument('--json',type=Path,default=ROOT/'build/test-coverage.json')
    ap.add_argument('--seconds',type=int,default=600)
    args=ap.parse_args(argv)
    deadline=time.monotonic()+args.seconds
    rows=[]
    for path in args.paths or corpus() + ['conformance/testing/acme.coverage']:
        remaining=deadline-time.monotonic()
        if remaining<2:
            rows.append(dict(path=path,ok=False,error='coverage comparison deadline passed'));break
        row=compare(path,min(90,remaining/2));rows.append(row)
        print(('PASS' if row['ok'] else 'FAIL')+' '+path,flush=True)
    remaining=deadline-time.monotonic()
    if remaining>=4:
        try: rows.append(command_contract(min(90,remaining/4)))
        except subprocess.TimeoutExpired as e: rows.append(dict(path='coverage CLI contract',ok=False,error=str(e)))
    else: rows.append(dict(path='coverage CLI contract',ok=False,error='deadline passed'))
    ok=bool(rows) and all(r['ok'] for r in rows)
    args.json.parent.mkdir(parents=True,exist_ok=True)
    args.json.write_text(json.dumps(dict(ok=ok,rows=rows),indent=2)+'\n')
    print(f"coverage agreement: {'PASS' if ok else 'FAIL'} ({sum(r['ok'] for r in rows)}/{len(rows)})")
    return 0 if ok else 1

if __name__=='__main__': raise SystemExit(main())
