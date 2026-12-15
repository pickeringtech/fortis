"""R5–R8 loopback proof: an external SQLite lock, readiness recovery and bounded rate buckets.

Each server runs under timeout; each client and process wait has a finite deadline.
"""
import argparse
from contextlib import closing
import os
import http.client
import http.server
import threading
import socket
import json
from pathlib import Path
import sqlite3
import subprocess
import sys
import time

HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE))
import service_check as service
import otlp_check
import hostcmd
import parallel
ROOT=HERE.parent.parent
PROGRAM=ROOT/'conformance/programs/v05_limits_served.ft'


def command(backend, program=PROGRAM, name="service"):
    program = str(program)
    (ROOT/'build/request-policy').mkdir(parents=True,exist_ok=True)
    if backend == 'interpreter': return [sys.executable,'-I',str(service.FORTIS),'run',program,'--format','json']
    if backend == 'vm': return [str(service.FORTISC),'vm',program,'--stdout']
    exe=ROOT/'build/request-policy'/name
    with (exe.parent/'build.log').open('w', encoding='utf-8', newline='') as log:
        try:
            result=subprocess.run([*hostcmd.deadline('20m'),str(service.FORTISC),'build',program,'--out',str(exe)],cwd=ROOT,stdout=log,stderr=subprocess.STDOUT,timeout=1210)
        except subprocess.TimeoutExpired:
            if hostcmd.timeout_tool() is not None: raise   # the wrapper's deadline, not Python's (D-2211)
            result=subprocess.CompletedProcess([], 124)   # Python's deadline, as `timeout` reports its own
    if result.returncode: raise AssertionError(f'native build exit={result.returncode}: {(exe.parent/"build.log").read_text(encoding='utf-8')[-4000:]}')
    return [str(exe)]


def ask(server,path,headers=None,method="GET",body=None):
    connection=http.client.HTTPConnection('127.0.0.1',server.port,timeout=15)
    try:
        connection.request(method,path,body=body,headers=headers or {})
        response=connection.getresponse()
        headers=dict((k.lower(),v) for k,v in response.getheaders())
        headers['cookies']=[v for k,v in response.getheaders() if k.lower()=='set-cookie']
        return response.status,headers,response.read().decode()
    finally: connection.close()


class Served(service.Served):
    # Foreground timeout forwards a stop once to the server, without signalling its process group too.
    def close(self):
        try:
            if self.proc.poll() is None: self.stop(8)
        finally: super().close()


KEY={'APP__SESSION_KEY':'0123456789abcdef0123456789abcdef','OTEL_SDK_DISABLED':'true'}

class Slow(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        status = 201 if self.path.endswith('/first') else 202 if self.path.endswith('/second') else 200
        if status == 200: time.sleep(2.5)
        try:
            self.send_response(status);self.end_headers();self.wfile.write(b'ok')
        except (BrokenPipeError,ConnectionResetError): pass
    def log_message(self,*args): pass


def said(running,message,times,seconds=15):
    """Wait until the program has logged MESSAGE so many times, or SECONDS have passed; what it logged is judged later."""
    until=time.monotonic()+seconds
    while time.monotonic()<until:
        records=service.json_records('\n'.join(running.output()))
        if sum(r.get('kind')=='log' and r.get('message')==message for r in records)>=times: return
        time.sleep(.05)


def login(running,name,secure=True,expected=303):
    status,headers,_=ask(running,'/login')
    assert status==200
    cookie=headers['cookies'][0].split(';')[0]
    token=cookie.split('=',1)[1]
    request={'Cookie':cookie,'X-CSRF-Token':token,'Host':'shop.example',
             'Origin':('https' if secure else 'http')+'://shop.example','X-Forwarded-Proto':'https'}
    status,headers,body=ask(running,'/login/'+name,request,'POST','')
    assert status==expected,(status,body)
    if expected==303:
        assert headers['location']=='/login'
        assert all('; Secure;' in v for v in headers['cookies']),headers
    return '; '.join(v.split(';')[0] for v in headers['cookies'])


def untrusted(cmd):
    running=Served([*hostcmd.deadline('--foreground','--kill-after=5s','180s'),*cmd],dict(KEY,APP__TRUST='false'))
    hostcmd.watch(running.proc,185)   # Windows: Python's deadline in place of `timeout`'s
    try:
        assert running.wait_bound(60),running.output()
        login(running,'reader',expected=403)
        login(running,'reader',secure=False)
        for n in range(3): assert ask(running,'/limited',{'X-Forwarded-For':f'198.51.100.{n}'})[0]==200
        assert ask(running,'/limited',{'X-Forwarded-For':'203.0.113.1'})[0]==429
        code=running.stop(8)
        assert code==0, f'shutdown exit={code}: {running.output()}'
        records=service.json_records('\n'.join(running.output()))
        access=[r for r in records if r.get('kind')=='access']
        assert all(r['client']=='127.0.0.1' and r['scheme']=='http' for r in access),access
    finally: running.close()


def settled(running, tag, message, seconds=60):
    """Wait until the served program logs `message` for request `tag`: a handler past its request deadline has ended
    (deadline_records holds each of these records). A loaded machine slows the handler's own unwinding, not what the
    next request must see once it has ended, so the next request waits for this event rather than for a time."""
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline and running.proc.poll() is None:
        records = service.json_records('\n'.join(running.output()))
        if any(r.get('kind') == 'log' and r.get('request') == tag and r.get('message') == message for r in records):
            return
        time.sleep(0.02)
    raise AssertionError(('a handler past its deadline did not end', tag, message, running.output()[-5:]))


def deadline_cases(running, backend):
    """D-1560/61/62, D-1573 and D-1531, using the same served application and bounded clients."""
    results = {}
    def hit(tag, path):
        begin = time.monotonic()
        results[tag] = (*ask(running, path, {'X-Request-Id': tag}), time.monotonic() - begin)
    # Equal deadlines race: the second request can still be live when the first releases
    # the program thread. Establish the holder, then queue a much shorter deadline (D-1584).
    threads = [threading.Thread(target=hit, args=('nap-1', '/nap')),
               threading.Thread(target=hit, args=('nap-2', '/nap-queued'))]
    threads[0].start()
    deadline = time.monotonic() + 5
    while True:
        records = service.json_records('\n'.join(running.output()))
        if any(r.get('request') == 'nap-1' and r.get('message') == 'nap start' for r in records):
            break
        assert time.monotonic() < deadline and running.proc.poll() is None, (
            'holding request did not start', {'alive': running.proc.poll() is None,
             'log_bytes': sum(len(line) for line in running.output()), 'tail': running.output()[-5:]})
        time.sleep(0.005)
    threads[1].start()
    for thread in threads:
        thread.join(20)
        assert not thread.is_alive(), 'concurrent deadline client did not finish within 20s'
    settled(running, 'nap-1', 'handler finished after request deadline')
    assert ask(running, '/ready')[0] == 200
    hit('block-control', '/deadline-block/0')
    assert results['block-control'][0] == 200 and results['block-control'][2] == '4'
    burn = {'interpreter': 8000, 'vm': 3000000, 'native': 400000000}[backend]
    hit('block-deadline', f'/deadline-block/{burn}')
    settled(running, 'block-deadline', 'block defer')
    assert ask(running, '/ready')[0] == 200
    for intrinsic in ('lock', 'sleep'):
        hit(intrinsic + '-control', f'/deadline-{intrinsic}/0')
        assert results[intrinsic + '-control'][0] == 200
        hit(intrinsic + '-deadline', f'/deadline-{intrinsic}/{burn}')
        settled(running, intrinsic + '-deadline', 'handler finished after request deadline')
        assert ask(running, '/ready')[0] == 200
    hit('recursive-deadline', '/deadline-recursive')
    settled(running, 'recursive-deadline', 'recursive defer')
    assert ask(running, '/ready')[0] == 200
    # D-1562 is timing only and carried to v1.0: pin the response/records, report timing.
    for tag, route in [('cpu-deadline', 'deadline-cpu'), ('sync-cpu-deadline', 'deadline-sync-cpu')]:
        hit(tag, f'/{route}/{burn}')
        settled(running, tag, 'handler finished after request deadline')
        assert ask(running, '/ready')[0] == 200
    for tag, (status, _, body, elapsed) in results.items():
        if tag.endswith('-control'): continue
        assert status == 503 and json.loads(body)['code'] == 'http.timeout', (tag, status, body)
        assert elapsed < 12, (tag, elapsed)
    return {tag: round(result[3], 3) for tag, result in results.items()}


def deadline_records(records):
    def logs(tag, message):
        return [r for r in records if r.get('kind') == 'log' and r.get('request') == tag and r.get('message') == message]
    tags = ('nap-1', 'nap-2', 'block-deadline', 'recursive-deadline', 'cpu-deadline', 'sync-cpu-deadline', 'lock-deadline', 'sleep-deadline')
    for tag in tags:
        access = [r for r in records if r.get('kind') == 'access' and r.get('request') == tag]
        assert len(access) == 1 and access[0]['status'] == 503 and access[0].get('timeout') is True, (tag, access)
    started = [tag for tag in tags[:2] if logs(tag, 'nap start')]
    assert started == ['nap-1'], ('nap bodies', started)
    for tag in tags[:2]:
        expected = int(tag in started)
        assert len(logs(tag, 'nap start')) == expected
        assert len(logs(tag, 'nap defer')) == expected
        assert not logs(tag, 'nap done')
        assert len(logs(tag, 'handler finished after request deadline')) == expected
    for tag, prefix in [('block-deadline', 'block'), ('recursive-deadline', 'recursive')]:
        assert len(logs(tag, prefix + ' defer')) == 1, (tag, 'missing defer')
        assert not logs(tag, prefix + ' joined'), (tag, 'continued after cancellation')
    for intrinsic in ('lock', 'sleep'):
        tag = intrinsic + '-deadline'
        for message in (intrinsic + ' start', intrinsic + ' defer', 'handler finished after request deadline'):
            assert len(logs(tag, message)) == 1, (tag, message)
        assert not logs(tag, intrinsic + ' joined'), (tag, 'continued after intrinsic await')
        for suffix in ('start', 'defer', 'joined'):
            assert len(logs(intrinsic + '-control', intrinsic + ' ' + suffix)) == 1
    assert len(logs('block-control', 'block joined')) == 1
    assert len(logs('block-control', 'block defer')) == 1
    for tag, prefix in [('cpu-deadline', 'cpu'), ('sync-cpu-deadline', 'sync cpu')]:
        assert len(logs(tag, prefix + ' defer')) == 1
        assert len(logs(tag, 'handler finished after request deadline')) == 1


def judge(backend):
    cmd=command(backend)
    collector=otlp_check.Receiver()
    telemetry={'OTEL_EXPORTER_OTLP_ENDPOINT':f'http://127.0.0.1:{collector.server.server_port}',
               'OTEL_EXPORTER_OTLP_TRACES_ENDPOINT':f'http://127.0.0.1:{collector.server.server_port}/v1/traces',
               'OTEL_EXPORTER_OTLP_PROTOCOL':'http/json','OTEL_EXPORTER_OTLP_TRACES_PROTOCOL':'http/json',
               'OTEL_EXPORTER_OTLP_HEADERS':'x-private=OTLP_PRIVATE_SECRET',
               'OTEL_EXPORTER_OTLP_TRACES_HEADERS':'x-private=OTLP_PRIVATE_SECRET',
               'OTEL_EXPORTER_OTLP_TIMEOUT':'1000','OTEL_EXPORTER_OTLP_TRACES_TIMEOUT':'1000',
               'OTEL_TRACES_SAMPLER':'always_on','OTEL_TRACES_SAMPLER_ARG':'1','OTEL_SDK_DISABLED':'false'}
    slow=http.server.ThreadingHTTPServer(('127.0.0.1',0),Slow)
    thread=threading.Thread(target=slow.serve_forever,daemon=True);thread.start()
    running=Served([*hostcmd.deadline('--foreground','--kill-after=5s','180s'),*cmd],dict(KEY,**telemetry,APP__SLOW_PORT=str(slow.server_port)))
    hostcmd.watch(running.proc,185)
    try:
        assert running.wait_bound(60), f'start failed: alive={running.proc.poll() is None}, output={running.output()}'
        root=Path(running.tmp.name)/'root'
        assert ask(running,'/ready')[0] == 200
        # A directory is unambiguously unreachable even for a privileged process. The program holds the database open
        # while it serves, and Windows moves no file another process holds open (WinError 32), so there the
        # replacement is left out, and said (D-2216)
        if hostcmd.windows():
            print('request policy: readiness over a replaced database left out on this host: Windows moves no file '
                  'the program holds open', flush=True)
        else:
            path=root/'main.db'; saved=root/'saved.db'; path.rename(saved);path.mkdir()
            try: assert ask(running,'/ready')[0] == 503
            finally: path.rmdir();saved.rename(path)
            assert ask(running,'/ready')[0] == 200
        forward={'X-Forwarded-For':'192.0.2.9, 198.51.100.7, 127.0.0.2','X-Forwarded-Proto':'https'}
        for _ in range(3): assert ask(running,'/limited',forward)[0] == 200
        status,headers,body=ask(running,'/limited',forward)
        assert status == 429 and json.loads(body)['code'] == 'http.rate_limited',(status,body)
        assert 1190 <= int(headers['retry-after']) <= 1200,headers
        assert ask(running,'/limited',{'X-Forwarded-For':'198.51.100.8'})[0] == 200
        # Rate refusal precedes reading the body, even with Content-Length still outstanding.
        with socket.create_connection(('127.0.0.1',running.port),timeout=3) as sock:
            sock.sendall(b'GET /limited HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 198.51.100.7\r\nContent-Length: 100\r\nConnection: close\r\n\r\n')
            response=http.client.HTTPResponse(sock);response.begin();assert response.status==429
        for _ in range(3): assert ask(running,'/limited',{'X-Forwarded-For':'2001:db8:1:2::1'})[0]==200
        assert ask(running,'/limited',{'X-Forwarded-For':'2001:db8:1:2::2'})[0]==429
        assert ask(running,'/limited',{'X-Forwarded-For':'2001:db8:1:3::2'})[0]==200
        for _ in range(3): assert ask(running,'/limited',{'X-Forwarded-For':'::ffff:198.51.100.70'})[0]==200
        assert ask(running,'/limited',{'X-Forwarded-For':'198.51.100.70'})[0]==429
        assert ask(running,'/limited',{'X-Forwarded-For':'::ffff:198.51.100.71'})[0]==200
        for name,chain in (
            ('left',[('X-Forwarded-For','PRIVATE_BAD_HOP, 198.51.100.72')]),
            ('split',[('X-Forwarded-For','PRIVATE_BAD_HOP'),('X-Forwarded-For','198.51.100.73')]),
            ('port',[('X-Forwarded-For','198.51.100.74:1234')]),
            ('bad',[('X-Forwarded-For','198.51.100.75, PRIVATE_BAD_HOP')])):
            status,_=otlp_check.raw_request(running.port,'/limited','1.1',chain+[('X-Request-Id','proxy-'+name)])
            assert status==200,(name,status)
        alice=login(running,'alice')
        for _ in range(3): assert ask(running,'/who',{'Cookie':alice})[0]==200
        assert ask(running,'/who',{'Cookie':alice,'X-Forwarded-For':'203.0.113.9'})[0]==429
        assert ask(running,'/who')[0]==401
        bob=login(running,'bob')
        assert ask(running,'/who',{'Cookie':bob})[0]==200
        for _ in range(5): assert ask(running,'/global')[0]==200
        assert ask(running,'/global')[0]==429
        for _ in range(7): assert ask(running,'/health')[0] == 200
        for _ in range(7): assert ask(running,'/ready')[0] == 200
        assert ask(running,'/metrics')[0]==200
        status,_,body=ask(running,'/fanout')
        assert status==200 and json.loads(body)==[201,202],(status,body)
        deadline_timing = deadline_cases(running, backend)
        begin=time.monotonic()
        status,_,body=ask(running,'/async-write',{'X-Request-Id':'async-deadline'})
        elapsed=time.monotonic()-begin
        assert status==503 and json.loads(body)['code']=='http.timeout',(status,body)
        assert .8 <= elapsed < 2.5,f'async 503 took {elapsed:.3f}s'
        assert ask(running,'/ready')[0]==200
        with closing(sqlite3.connect(root/'main.db',timeout=2)) as db:
            assert db.execute('SELECT count(*) FROM items').fetchone()==(0,), 'a timed-out request committed a transaction'
        begin=time.monotonic()
        status,_,body=ask(running,'/async-held-write',{'X-Request-Id':'async-held-deadline'})
        elapsed=time.monotonic()-begin
        assert status==503 and json.loads(body)['code']=='http.timeout',(status,body)
        assert .8 <= elapsed < 2.5,f'held-Tx 503 took {elapsed:.3f}s'
        assert ask(running,'/ready')[0]==200
        with closing(sqlite3.connect(root/'main.db',timeout=2)) as db:
            assert db.execute('SELECT count(*) FROM items').fetchone()==(0,), 'the handler-owned transaction did not roll back'
        locker=sqlite3.connect(root/'locked.db',timeout=1,isolation_level=None)
        try:
            locker.execute('BEGIN EXCLUSIVE')
            begin=time.monotonic()
            status,_,body=ask(running,'/write',{'X-Request-Id':'deadline-proof','traceparent':otlp_check.TRACEPARENT})
            elapsed=time.monotonic()-begin
            assert status == 503 and json.loads(body)['code'] == 'http.timeout',(status,body)
            assert .8 <= elapsed < 2.5,f'503 took {elapsed:.3f}s'
            # The response was delivered while the outside lock was still held, which is kept until the program has said
            # that its own wait ended at the deadline: SQLite counts the sleeps it asked for, not the time they took, so on
            # a host that oversleeps the wait ends later than a fixed pause would (D-2279)
            said(running,'data.busy',2)
        finally: locker.execute('ROLLBACK');locker.close()
        assert ask(running,'/ready')[0] == 200
        locker=sqlite3.connect(root/'locked.db',timeout=1,isolation_level=None)
        try:
            locker.execute('BEGIN EXCLUSIVE')
            status,headers,body=ask(running,'/page')
            assert status==503 and headers['content-type'].startswith('text/html') and 'http.timeout' in body,(status,body)
            time.sleep(.1)
            begin=time.monotonic()
            status,_,body=ask(running,'/wide')
            assert status==503 and json.loads(body)['code']=='http.timeout',(status,body)
            assert 1.8 <= time.monotonic()-begin < 3.5
            time.sleep(.1)
        finally: locker.execute('ROLLBACK');locker.close()
        begin=time.monotonic()
        status,_,body=ask(running,'/client',{'X-Request-Id':'client-deadline'})
        assert status==503 and json.loads(body)['code']=='http.timeout',(status,body)
        assert .8 <= time.monotonic()-begin < 2.5
        assert ask(running,'/ready')[0]==200
        with closing(sqlite3.connect(root/'main.db')) as db:
            assert db.execute('SELECT count(*) FROM items').fetchone() == (0,), 'timed-out transaction committed'
        code=running.stop(8)
        assert code==0, f'shutdown exit={code}: {running.output()}'
        records=service.json_records('\n'.join(running.output()))
        access=[r for r in records if r.get('kind')=='access' and r.get('request')=='deadline-proof']
        assert len(access)==1 and access[0]['status']==503 and access[0].get('timeout') is True,access
        late=[r for r in records if r.get('level')=='warn' and r.get('request')=='deadline-proof']
        assert len(late)==1 and int(late[0]['fields']['lateness_ns']) >= 0,late
        deadline_records(records)
        async_access=[r for r in records if r.get('kind')=='access' and r.get('request')=='async-deadline']
        assert len(async_access)==1 and async_access[0]['status']==503 and async_access[0].get('timeout') is True,async_access
        deferred=[r for r in records if r.get('message')=='async deferred' and r.get('request')=='async-deadline']
        assert len(deferred)==1,deferred
        cleanup = sum(r.get('kind')=='observation-event' and r.get('schema')=='TransactionCleanup' for r in records)
        # The VM's command protocol writes observation metadata as canonical record lines.
        cleanup += '\n'.join(running.output()).count('record: kind=observation-event; schema=TransactionCleanup;') if backend == 'vm' else 0
        assert cleanup==2, f'transaction cleanup records: {cleanup}'
        assert sum(r.get('message')=='inner deferred' and r.get('request')=='async-deadline' for r in records)==1,records
        held_access=[r for r in records if r.get('kind')=='access' and r.get('request')=='async-held-deadline']
        assert len(held_access)==1 and held_access[0]['status']==503 and held_access[0].get('timeout') is True,held_access
        assert sum(r.get('message')=='held async deferred' and r.get('request')=='async-held-deadline' for r in records)==1,records
        assert sum(r.get('message')=='inner deferred' and r.get('request')=='async-held-deadline' for r in records)==1,records
        busy=[r for r in records if r.get('kind')=='log' and r.get('message')=='data.busy']
        assert len(busy)==2,busy
        assert any(r.get('message')=='http.timeout' and r.get('request')=='client-deadline' for r in records),records
        forwarded=[r for r in records if r.get('kind')=='access' and r.get('route')=='/limited']
        assert forwarded[0]['client']=='198.51.100.7' and forwarded[0]['scheme']=='https',forwarded
        proxy_records={r.get('request'):r for r in records if r.get('kind')=='access' and r.get('request','').startswith('proxy-')}
        assert {k:v['client'] for k,v in proxy_records.items()}=={'proxy-left':'198.51.100.72','proxy-split':'198.51.100.73','proxy-port':'198.51.100.74','proxy-bad':'127.0.0.1'},proxy_records
        warnings=[r for r in records if r.get('kind')=='log' and r.get('request')=='proxy-bad']
        assert len(warnings)==1 and warnings[0]['level']=='warn',warnings
        assert 'PRIVATE_BAD_HOP' not in json.dumps(records)
        assert not collector.errors,collector.errors
        spans=[span for span in collector.spans() if span['traceId']==otlp_check.INCOMING_TRACE]
        root_spans=[span for span in spans if span['name']=='GET /write' and span['kind']==2]
        assert len(root_spans)==1,root_spans
        root_span=root_spans[0]
        attrs={a['key']:a['value'] for a in root_span['attributes']}
        assert int(attrs['http.response.status_code']['intValue'])==503,attrs
        assert attrs['error.type']['stringValue']=='http.timeout',attrs
        assert root_span['parentSpanId']==otlp_check.INCOMING_PARENT,root_span
        assert int(root_span['endTimeUnixNano'])-int(root_span['startTimeUnixNano']) < 2_500_000_000,root_span
        assert access[0]['trace']==otlp_check.INCOMING_TRACE and late[0]['trace']==otlp_check.INCOMING_TRACE,(access,late)
        assert any(span['kind']==3 and span.get('parentSpanId')==root_span['spanId'] for span in spans),spans
        untrusted(cmd)
        return {'backend':backend,'status':'PASS','timeout_seconds':round(elapsed,3),'deadline_seconds':deadline_timing}
    except BaseException as e:
        raise AssertionError(f'{backend}: {e}; alive={running.proc.poll() is None}; log bytes={sum(len(x) for x in running.output())}; tail={str(running.output())[-6000:]}') from e
    finally:
        running.close();slow.shutdown();slow.server_close();thread.join(timeout=3);collector.close()



def review_case(cmd, backend, case):
    running=Served([*hostcmd.deadline('--foreground','--kill-after=5s','120s'),*cmd],dict(KEY,APP__SESSIONS='false' if case=='withheld_plain' else 'true'))
    hostcmd.watch(running.proc,125)
    sockets=[]
    try:
        assert running.wait_bound(60), running.output()
        if case == 'session_load':
            path=Path(running.tmp.name)/'root/main.db'; saved=path.with_name('saved.db')
            path.rename(saved); path.mkdir()
            try:
                status,_,body=ask(running,'/who',{'Cookie':'__Host-fortis-session='+'a'*64})
                assert status==500 and 'http.internal_error' in body,(status,body)
            finally: path.rmdir();saved.rename(path)
        else:
            headers={}
            if case != 'withheld_plain':
                status,got,_=ask(running,'/login')
                assert status==200
                cookie=got['cookies'][0].split(';')[0]
                headers={'Cookie':cookie,'X-CSRF-Token':cookie.split('=',1)[1],'Host':'shop.example','Origin':'http://shop.example'}
            if case.startswith('withheld_'):
                # Same CPU allowance as Rust's available_parallelism; interpreter has one serving slot.
                workers=1 if backend=='interpreter' else max(4,parallel.cores())
                for _ in range(workers+1):
                    sock=socket.create_connection(('127.0.0.1',running.port),timeout=1)
                    sockets.append(sock)
                    lines=['POST /body HTTP/1.1','Content-Type: application/json','Content-Length: 7','Connection: close']
                    if not headers: lines.append('Host: localhost')
                    lines += [f'{k}: {v}' for k,v in headers.items()]
                    sock.sendall(('\r\n'.join(lines)+'\r\n\r\n').encode())
                time.sleep(.2)
                with socket.create_connection(('127.0.0.1',running.port),timeout=1) as sock:
                    begun=time.monotonic()
                    sock.sendall(b'GET /ping HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n')
                    response=http.client.HTTPResponse(sock);response.begin();response.read()
                    assert response.status==200 and time.monotonic()-begun<1
            else:
                status,got,_=ask(running,'/sign-in',headers,'POST','')
                assert status==303
                cookie='; '.join(v.split(';')[0] for v in got['cookies'])
                lock=sqlite3.connect(Path(running.tmp.name)/'root/main.db',isolation_level=None)
                lock.execute('BEGIN IMMEDIATE')
                result=[]
                thread=threading.Thread(target=lambda: result.append(ask(running,'/block')))
                thread.start()
                try:
                    time.sleep(.2)
                    assert ask(running,'/expired',{'Cookie':cookie})[0]==503
                finally:
                    lock.execute('ROLLBACK');lock.close();thread.join(10)
                assert not thread.is_alive() and result[0][0]==200,result
                assert ask(running,'/ping')[0]==200
                assert ask(running,'/expired',{'Cookie':cookie})[0]==200, 'expired request spent its token'
        for sock in sockets: sock.close()
        sockets.clear()
        assert running.stop(8)==0,running.output()
        if case=='session_load':
            records=service.json_records('\n'.join(running.output()))
            assert any(r.get('kind')=='log' and r.get('message')=='session storage failed' for r in records),records
        return {'backend':backend,'case':case,'status':'PASS'}
    except Exception as exc:
        output='\n'.join(running.output())
        raise AssertionError(f'{case}: {exc}; alive={running.proc.poll() is None}; log bytes={len(output)}; tail={output[-3000:]}') from exc
    finally:
        for sock in sockets: sock.close()
        running.close()


def review(backend):
    cmd=command(backend,ROOT/'tests/cases/http/runtime_review.ft','review')
    failures=[]
    for case in ('withheld_plain','withheld_session','session_load','expired'):
        try: print(json.dumps(review_case(cmd,backend,case)),flush=True)
        except Exception as exc:
            failures.append(case)
            print(json.dumps({'backend':backend,'case':case,'status':'FAIL','detail':str(exc)}),flush=True)
    return failures


def startup_review(backend):
    import tempfile
    cmd=command(backend,ROOT/'tests/cases/http/startup_review.ft','startup-review')
    # the origin is the line `Probe.start(...)` is written on, not the elaborated text's, five lines later (D-1735)
    written=next(i for i,text in enumerate((ROOT/'tests/cases/http/startup_review.ft').read_text(encoding='utf-8').split('\n'),1) if 'Probe.start(' in text)
    for name,variables,code in (
        ('address',{'APP__ADDRESS':'999.0.0.1'},'runtime.port_unavailable'),
        ('telemetry',{'OTEL_EXPORTER_OTLP_PROTOCOL':'grpc'},'runtime.bad_telemetry')):
        env={k:v for k,v in os.environ.items() if not k.startswith(('APP__','OTEL_'))}
        env.update(variables)
        with tempfile.TemporaryDirectory(prefix='fortis-startup-review-') as root:
            env['FORTIS_DEV_ROOT']=root
            status,output=otlp_check.run_command(cmd,env,ROOT/f'build/request-policy/{backend}-startup-{name}.log')
        records=[r for r in service.json_records(output) if r.get('code')==code]
        assert status==1 and len(records)==1,(status,output)
        assert records[0]['origin']['function']=='main',records
        assert records[0]['origin']['line']==written,(written,records)
        print(json.dumps({'backend':backend,'case':'startup_'+name,'status':'PASS'}),flush=True)


def client_failure_review(backend):
    cmd=command(backend,ROOT/'tests/cases/http/client_failure_review.ft','client-failure-review')
    env={k:v for k,v in os.environ.items() if not k.startswith('OTEL_')}
    status,output=otlp_check.run_command(cmd,env,ROOT/f'build/request-policy/{backend}-client-failure.log')
    records=[r for r in service.json_records(output) if r.get('code')=='http.bad_request']
    assert status==1 and len(records)==1,(status,output)
    assert records[0]['payload']['target']=='http://127.0.0.1:28741',records
    assert 'PRIVATE_PATH' not in output and 'PRIVATE_QUERY' not in output,output
    print(json.dumps({'backend':backend,'case':'client_failure_origin','status':'PASS'}),flush=True)

def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--backend',choices=service.BACKENDS)
    parser.add_argument('--review-only',action='store_true')
    args=parser.parse_args()
    failures=[]
    for backend in [args.backend] if args.backend else service.BACKENDS:
        if not args.review_only: print(json.dumps(judge(backend)),flush=True)
        failures += review(backend)
        startup_review(backend)
        client_failure_review(backend)
    return int(bool(failures))

if __name__=='__main__': raise SystemExit(main())
