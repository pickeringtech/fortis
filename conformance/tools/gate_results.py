"""A step's result that a later step of the same gate run reads, instead of running the same check again.

`write(name, data)` keeps DATA in build/gate-results/NAME.json with the gate run (FORTIS_GATE_RUN, gate.py) and the commit
it belongs to, written whole. `read(name, step)` gives it to a later step: (data, None), or (None, why) when the result
is missing, from another gate run or of another commit, which the reader must treat as a failure, never as a reason to
pass. Outside a gate run whose steps include STEP (by hand, or in a CI shard without it) it gives (None, None): the
reader runs the check itself.
"""
import json
import os
import subprocess

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
FOLDER = os.path.join(ROOT, "build", "gate-results")


def head():
    """The checkout's commit, or None outside a git checkout."""
    r = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=ROOT, encoding="utf-8")
    return r.stdout.strip() or None if r.returncode == 0 else None


def write(name, data, environ=None):
    environ = os.environ if environ is None else environ
    os.makedirs(FOLDER, exist_ok=True)
    path = os.path.join(FOLDER, name + ".json")
    part = f"{path}.{os.getpid()}.part"
    with open(part, "w", encoding="utf-8", newline="") as out:
        json.dump({"gate_run": environ.get("FORTIS_GATE_RUN") or None, "commit": head(), "data": data}, out, indent=1)
    os.replace(part, path)


def read(name, step, environ=None):
    environ = os.environ if environ is None else environ
    run = environ.get("FORTIS_GATE_RUN")
    if not run or step not in environ.get("FORTIS_GATE_STEPS", "").split(","):
        return None, None
    try:
        with open(os.path.join(FOLDER, name + ".json"), encoding="utf-8") as source:
            kept = json.load(source)
    except (OSError, ValueError):
        return None, f"{name} is missing from this gate run ({run}), whose {step} step writes it"
    if kept.get("gate_run") != run:
        return None, f"{name} is from gate run {kept.get('gate_run')}, not this one ({run})"
    commit = head()
    if kept.get("commit") != commit:
        return None, f"{name} is of commit {kept.get('commit')}, not this tree's ({commit})"
    return kept["data"], None
