"""Run the v0.8 ledger's main on one backend, under a deadline, and compare what it prints with ledger.stdout."""
import argparse
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
import docset_check as docset
import hostcmd   # how this host starts the toolchain and bounds a child (D-1789, D-1794)

PACKAGE = Path(__file__).resolve().parent


def command(backend, work):
    """The command that runs the ledger's main on `backend`; native code is built first, under its own deadline."""
    if backend == 'interpreter':
        return [*hostcmd.command(docset.FORTIS), 'run', str(PACKAGE)]
    if backend == 'vm':
        return [*hostcmd.command(docset.FORTISC), 'vm', str(PACKAGE), '--stdout']
    executable = work / hostcmd.executable('ledger')  # by the host's executable name: Windows runs no name without .exe (D-2218)
    with (work / 'build.log').open('w', encoding='utf-8', newline='') as log:
        built = subprocess.run([*hostcmd.deadline('20m'), *hostcmd.command(docset.FORTIS), 'build', str(PACKAGE), '--out', str(executable)],
                               stdout=log, stderr=subprocess.STDOUT, timeout=1210)
    if built.returncode or not executable.exists():
        raise RuntimeError(f'native build exit={built.returncode}: {(work / "build.log").read_text(encoding='utf-8')[-2000:]}')
    return [str(executable)]


def judge(backend):
    """Print the ledger's output on `backend`, or fail with the exit status and the last of its standard error."""
    work = ROOT / 'build/showcase/ledger'
    work.mkdir(parents=True, exist_ok=True)
    ran = subprocess.run([*hostcmd.deadline('5m'), *command(backend, work)], capture_output=True, text=True, timeout=310,
                         cwd=work, encoding='utf-8')
    (work / f'{backend}.log').write_text(ran.stdout + ran.stderr, encoding='utf-8', newline='')
    if ran.returncode:
        raise RuntimeError(f'{backend} exit={ran.returncode}: {ran.stderr[-1500:]}')
    expected = (PACKAGE / 'ledger.stdout').read_text(encoding='utf-8')
    if ran.stdout != expected:
        raise AssertionError(f'{backend} printed:\n{ran.stdout}')
    print(ran.stdout, end='')


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    parser = argparse.ArgumentParser()
    parser.add_argument('--backend', choices=docset.BACKENDS, default='interpreter')
    judge(parser.parse_args().backend)
