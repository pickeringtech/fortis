"""DEL-38 criterion 3 (PROG-NFR-14 on the VM): a synchronous program starts no task thread; only a launch does.

`fortisc vm --probe` reports, for each program, the OS threads the VM started for tasks (exact) and the peak
thread count a watcher sampled from /proc/self/task while the program ran (a task's thread may be too short-lived
to sample, so the exact count decides), with the baseline and the launches. The two programs are interpreter/probe_threads.py's: a synchronous one,
and one that launches a single pool task. A host without /proc/self/task (Windows, macOS) has no sample: the probe
says `unavailable` for it, the exact counts decide alone, and the report says the sample is missing (X-1230).

  python3 -I conformance/tools/vm_probe.py"""
from __future__ import annotations

import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc")
sys.path.insert(0, ROOT)

from interpreter.probe_threads import POOL, SYNC  # noqa: E402


def parse(out: str):
    """The probe line's (baseline, peak, launches, threads), baseline and peak None where the host has no sample, and
    the program's output; None for a line that is missing."""
    m = re.search(r"probe: baseline (\d+|unavailable) peak (\d+|unavailable) launches (\d+) threads (\d+)", out)
    observed = re.search(r"^observed: (.*)$", out, re.M)
    counts = tuple(None if g == "unavailable" else int(g) for g in m.groups()) if m else None
    return counts, observed.group(1) if observed else None


def probe(src: str):
    d = tempfile.mkdtemp(prefix="fortis-vm-probe-")
    path = os.path.join(d, "probe.ft")
    open(path, "w", encoding="utf-8", newline="").write(src)
    out = subprocess.run([FORTISC, "vm", "--probe", path], capture_output=True, text=True, timeout=600, encoding="utf-8").stdout
    return parse(out)


def judge(sync, pool):
    """The report's lines and whether the probe holds: the exact counts decide, and a sample, where the host has one,
    must show no thread above the baseline for the synchronous program."""
    (sb, sp, sl, st), so = sync
    (pb, pp, pl, pt), po = pool
    def sampled(baseline, peak):
        return f"sampled peak {peak} (baseline {baseline})" if baseline is not None else "sampled peak unavailable on this host"
    lines = [f"synchronous program: {st} task threads started; {sampled(sb, sp)}; launches {sl}; output {so!r}",
             f"pool program: {pt} task threads started; {sampled(pb, pp)}; launches {pl}; output {po!r}"]
    ok = st == 0 and (sb is None or sp == sb) and sl == 0 and so == "sync" and pl == 1 and pt == 1 and po == "pool 1"
    note = "" if sb is not None else "; the exact counts alone, without a sample"
    lines.append("vm probe: " + (f"OK (no task thread without a launch{note})" if ok else "FAILED"))
    return lines, ok


def main():
    sync, pool = probe(SYNC), probe(POOL)
    if sync[0] is None or pool[0] is None:
        print("vm probe: FAILED (no probe line)")
        return 1
    lines, ok = judge(sync, pool)
    print("\n".join(lines))
    return 0 if ok else 1


if __name__ == "__main__":
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
