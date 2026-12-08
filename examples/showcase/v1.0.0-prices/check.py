"""The v1.0 prices example: `fortis migrate` brings `before/` to `prices/` byte for byte, and `prices/`'s main asks
three scripted loopback suppliers on every backend, natively all at once.

    timeout 40m python3 -I examples/showcase/v1.0.0-prices/check.py [--backends interpreter,vm,native] [--update]

1. **Migration.** A copy of `before/` (a v0.x package: no `edition:`, the older forms) is migrated by the tools
   themselves: `fortis migrate --check` and `fortisc migrate --check` list the same edits and exit 1, then
   `fortis migrate` checks and tests the copy, rewrites it, checks and tests it again, and exits 0. What both
   commands print is compared with `transcript.txt` and with what the guide's chapter on modules shows, and the
   migrated copy must equal `prices/` file for file, byte for byte. `prices/project.yaml` states `edition: 1`.
2. **The fan-out.** Three scripted suppliers listen on loopback in a separate process under a deadline. `main` runs
   on each backend and must print `prices.stdout`. Natively it asks for `/overlap`, which a supplier answers only
   once all three requests have arrived (a three-party rendezvous), so natively the output is the evidence that the
   three blocking calls overlap on the blocking pool's threads (LR 12.5; D-1526). The interpreter and the VM run
   blocking work one task at a time by design, so they ask for `/price`; `--require-overlap` holds them to the
   rendezvous too, which they fail.

`--update` rewrites `transcript.txt` from the tools; read the difference before committing it. Work files go under
`build/showcase/prices/`. No outside service is contacted, and every process this starts is stopped by its PID.
"""
import argparse
import http.server
import json
from pathlib import Path
import shutil
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import docset_check as docset  # noqa: E402
import hostcmd  # noqa: E402  how this host starts the toolchain and bounds a child (D-1789, D-1794)

HERE = Path(__file__).resolve().parent
BEFORE = HERE / 'before'
PACKAGE = HERE / 'prices'
WORK = ROOT / 'build/showcase/prices'
GUIDE = ROOT / 'docs/guide/04-modules.md'
SUPPLIERS = (('north', '17'), ('south', '19'), ('east', '15'))


def suppliers(directory, rendezvous=10.0, lifetime=60.0):
    """Serve the three suppliers until `directory/stop` appears or `lifetime` seconds pass. `/price` answers at once;
    `/overlap` answers only when all three suppliers hold a request (else 500 after `rendezvous` seconds)."""
    barrier = threading.Barrier(len(SUPPLIERS), timeout=rendezvous)

    class Supplier(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            status, body = 200, self.server.price
            if self.path == '/overlap':
                try:
                    barrier.wait()
                except threading.BrokenBarrierError:
                    status, body = 500, 'requests did not overlap'
            elif self.path != '/price':
                status, body = 404, 'no such path'
            try:
                self.send_response(status)
                self.end_headers()
                self.wfile.write(body.encode())
            except (BrokenPipeError, ConnectionResetError):
                pass

        def log_message(self, *args):
            pass

    servers, threads = [], []
    try:
        for _name, price in SUPPLIERS:
            server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), Supplier)
            server.price = price
            servers.append(server)
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            threads.append(thread)
        ports = Path(directory, 'ports.tmp')
        ports.write_text(json.dumps([s.server_port for s in servers]), encoding='utf-8', newline='')
        ports.replace(Path(directory, 'ports.json'))
        deadline = time.monotonic() + lifetime
        while not Path(directory, 'stop').exists() and time.monotonic() < deadline:
            time.sleep(.05)
        if not Path(directory, 'stop').exists():
            raise RuntimeError('supplier deadline passed')
    finally:
        for server in servers:
            server.shutdown()
            server.server_close()
        for thread in threads:
            thread.join(2)
            if thread.is_alive():
                raise RuntimeError('a supplier listener did not stop')


def files(directory):
    """The package's files, by relative path, with their bytes."""
    return {p.relative_to(directory).as_posix(): p.read_bytes() for p in sorted(directory.rglob('*')) if p.is_file()}


def guide_problems(page, outputs):
    """The outputs `page` (a guide chapter's Markdown) does not show exactly once, each as a whole `text` block."""
    blocks = ['\n'.join(b['lines']) + '\n' for b in docset.fences(page) if b['lang'] == 'text']
    return [f'the guide does not show this output exactly once:\n{output}'
            for output in dict.fromkeys(outputs) if blocks.count(output) != 1]


def path_for(backend, require_overlap):
    """The path `main` asks each supplier for: the rendezvous natively, or anywhere `require_overlap` asks for it."""
    return '/overlap' if require_overlap or backend == 'native' else '/price'


def migration(update):
    """Migrate a copy of before/ with both toolchains' commands; the problems found, none when all holds."""
    problems = []
    work = WORK / 'migrate'
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    shutil.copytree(BEFORE, work / 'prices')
    transcript, shown = [], []
    for tool, argv in (('fortis', [*hostcmd.command(docset.FORTIS), 'migrate', 'prices', '--check']),
                       ('fortisc', [*hostcmd.command(docset.FORTISC), 'migrate', 'prices', '--check'])):
        ran = subprocess.run([*hostcmd.deadline('10m'), *argv], cwd=work, capture_output=True, text=True, timeout=610, encoding='utf-8')
        if ran.returncode != 1:
            problems.append(f'{tool} migrate --check exited {ran.returncode}, not 1: {(ran.stdout + ran.stderr)[-800:]}')
        transcript.append(f'$ {tool} migrate prices --check\n{ran.stdout}')
        shown.append(ran.stdout)
    if files(work / 'prices') != files(BEFORE):
        problems.append('migrate --check wrote to the package')
    ran = subprocess.run([*hostcmd.deadline('20m'), *hostcmd.command(docset.FORTIS), 'migrate', 'prices'], cwd=work,
                         capture_output=True, text=True, timeout=1210, encoding='utf-8')
    if ran.returncode != 0:
        problems.append(f'fortis migrate exited {ran.returncode}: {(ran.stdout + ran.stderr)[-1500:]}')
    transcript.append(f'$ fortis migrate prices\n{ran.stdout}')
    shown.append(ran.stdout)
    actual = ''.join(transcript)
    pinned = HERE / 'transcript.txt'
    if update:
        pinned.write_text(actual, encoding='utf-8', newline='')
    elif actual != pinned.read_text(encoding='utf-8'):
        problems.append(f'the migration transcript differs from transcript.txt:\n{actual}')
    # the guide shows what the commands print, exactly (one `text` block each)
    problems += guide_problems(GUIDE.read_text(encoding='utf-8'), shown)
    migrated, wanted = files(work / 'prices'), files(PACKAGE)
    for name in sorted(set(migrated) | set(wanted)):
        if migrated.get(name) != wanted.get(name):
            problems.append(f'{name}: the migrated copy differs from prices/{name}')
    if b'\nedition: 1\n' not in wanted.get('project.yaml', b''):
        problems.append('prices/project.yaml does not state edition: 1')
    if b'edition:' in files(BEFORE).get('project.yaml', b''):
        problems.append('before/project.yaml states an edition; it is the v0.x form')
    return problems


def command(backend):
    """The argv that runs prices/'s main on `backend`; native code is built first, under its own deadline."""
    if backend == 'interpreter':
        return [*hostcmd.command(docset.FORTIS), 'run', str(PACKAGE), '--']
    if backend == 'vm':
        return [*hostcmd.command(docset.FORTISC), 'vm', str(PACKAGE), '--stdout', '--']
    executable = WORK / hostcmd.executable('prices')
    with (WORK / 'build.log').open('w', encoding='utf-8', newline='') as log:
        built = subprocess.run([*hostcmd.deadline('20m'), *hostcmd.command(docset.FORTIS), 'build', str(PACKAGE),
                                '--out', str(executable)], stdout=log, stderr=subprocess.STDOUT, timeout=1210)
    if built.returncode or not executable.exists():
        raise RuntimeError(f'native build exit={built.returncode}: {(WORK / "build.log").read_text(encoding='utf-8')[-2000:]}')
    return [str(executable)]


def fan_out(backend, require_overlap):
    """Run main on `backend` against the scripted suppliers; the problems found, none when it printed prices.stdout."""
    path = path_for(backend, require_overlap)
    argv = command(backend)
    directory = WORK / f'suppliers-{backend}'
    shutil.rmtree(directory, ignore_errors=True)
    directory.mkdir(parents=True)
    with (WORK / f'{backend}-suppliers.log').open('w', encoding='utf-8', newline='') as log:
        supplier = subprocess.Popen([*hostcmd.deadline('--foreground', '--kill-after=3s', '70s'), sys.executable, '-I',
                                     str(HERE / 'check.py'), '--suppliers', str(directory)], stdout=log, stderr=log)
        hostcmd.watch(supplier, 73)                      # Windows: Python's deadline in place of `timeout`'s
        try:
            ports_file = directory / 'ports.json'
            deadline = time.monotonic() + 15
            while not ports_file.exists() and supplier.poll() is None and time.monotonic() < deadline:
                time.sleep(.05)
            if not ports_file.exists():
                return [f'{backend}: the suppliers did not start: alive={supplier.poll() is None}; '
                        f'log={(WORK / f"{backend}-suppliers.log").read_text(encoding='utf-8')[-800:]}']
            urls = [f'http://127.0.0.1:{port}' for port in json.loads(ports_file.read_text(encoding='utf-8'))]
            ran = subprocess.run([*hostcmd.deadline('5m'), *argv, path, *urls], capture_output=True, text=True,
                                 timeout=310, cwd=WORK, encoding='utf-8')
            (WORK / f'{backend}.log').write_text(ran.stdout + ran.stderr, encoding='utf-8', newline='')
            if ran.returncode:
                return [f'{backend} ({path}) exit={ran.returncode}: {ran.stderr[-1500:]}']
            expected = (HERE / 'prices.stdout').read_text(encoding='utf-8')
            if ran.stdout != expected:
                return [f'{backend} ({path}) printed:\n{ran.stdout}']
            print(f'{backend} ({path}):\n{ran.stdout}', end='')
            return []
        finally:
            (directory / 'stop').touch()
            try:
                code = supplier.wait(timeout=8)
            except subprocess.TimeoutExpired:
                supplier.terminate()
                supplier.wait(timeout=5)
                code = 'timed out'
            if code:
                print(f'{backend}: the suppliers exited {code}', file=sys.stderr)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--backends', default=','.join(docset.BACKENDS))
    parser.add_argument('--suppliers')
    parser.add_argument('--update', action='store_true', help='rewrite transcript.txt from the tools')
    parser.add_argument('--require-overlap', action='store_true',
                        help='hold every backend to the rendezvous: native code passes it; the interpreter and the VM fail it')
    args = parser.parse_args()
    if args.suppliers:
        suppliers(args.suppliers)
        return 0
    WORK.mkdir(parents=True, exist_ok=True)
    problems = migration(args.update)
    for backend in [b for b in args.backends.split(',') if b]:
        if backend not in docset.BACKENDS:
            parser.error(f'unknown backend {backend}')
        problems += fan_out(backend, args.require_overlap)
    for problem in problems:
        print(f'FAIL {problem}')
    print(f"prices: {'PASS' if not problems else 'FAIL'}")
    return 1 if problems else 0


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
