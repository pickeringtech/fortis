"""Regenerate committed locks with both writers, preserving the two intentional refusal mutations."""
import subprocess
import sys
from pathlib import Path
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / 'conformance/tools'))
from package_pins_check import FORTIS, FORTISC, command
import package_lock


def main():
    paths = subprocess.check_output(['git', 'ls-files', '*fortis.lock'], cwd=ROOT, text=True, encoding='utf-8').splitlines()
    for path in paths:
        lockpath = ROOT / path
        directory = lockpath.parent
        search = ROOT / 'conformance/packages' if path.startswith('conformance/lock/') else directory.parent
        snapshots = []
        for tool in (FORTIS, FORTISC):
            code, records, text = command(tool, 'lock', '--search', search, directory)
            if code:
                raise AssertionError((path, code, records, text))
            snapshots.append(lockpath.read_bytes())
        assert snapshots[0] == snapshots[1], path
        lock = package_lock.Lock.parse(snapshots[0].decode())
        if directory.name == 'lock.manifest':
            del lock.packages['acme.util@2.0.0']
        elif directory.name == 'lock.digest':
            lock.packages['acme.billing@1.4.0'] = '0' * 64
        lockpath.write_text(lock.render(), encoding='utf-8', newline='')
        print('identical writers: ' + path, flush=True)
    return 0


if __name__ == '__main__':
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
