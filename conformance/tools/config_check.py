"""v0.3 R8, R9 and the release check's secret canaries (X-905): `Config.load` with real layers, on every backend.

Each case under conformance/config/ is a program `<case>.ft` and its setting `<case>.json`: the configuration files,
the `.env` text and mode, the environment variables and the arguments it runs with, the console lines and exit
status it must give, text its standard error must contain, and text that must appear in no byte it writes. Every
`{canaryN}` in a setting is replaced by a fresh random value for the run, so a secret that leaks is found whatever it
is. The files are written into a fresh development root (FORTIS_DEV_ROOT); the environment is the case's alone, beside
PATH and the root. A setting with `"dev_root": "fresh"` sets no FORTIS_DEV_ROOT, so each backend makes its own root,
under a temporary directory of the case's (D-1297), and `"umask"` runs the program with that umask. Each case runs on
the interpreter, the VM and a native build of it. D-1299 to D-1301 add `dev_root` settings `empty`, `missing`, `file`,
`dangling`, `relative` and `link`; `tmpdir` settings `missing`, `readonly`, `file` and `empty`; fixture `directories`,
`links` and octal `modes`; an expected failure `payload`; `still_absent` and `unchanged` postconditions. `skip_root`
skips permission rows with an explicit reason when run as root. D-1305 adds `root`, a directory of the case that is
the development root, so the case's other directories are outside it, and `race`: while the program runs, a thread
swaps symbolic links into the paths it uses (a `link` put in and taken away, a `file` replaced by a link and back, a
`directory` replaced by a link and back), and `still_absent` and `unchanged` then show that nothing left the root.
D-1298: a backend that makes its own root under the case's TMPDIR removes it when the run ends. Rows whose backend
makes its own root bind a case-owned directory over /tmp in a Linux mount namespace, so even an incorrect fallback
stays inside the case, and it is read-only unless /tmp is the right parent; where no user namespace is allowed they
run without one, and say so.
`--case PREFIX` selects fixtures for a focused reproduction.

`python3 -I conformance/tools/config_check.py [--binary PATH]`; native_check.py calls `check()` after building the
compiler."""
import json
import os
from pathlib import Path
import re
import secrets
import subprocess
import sys
import tempfile
import threading

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "conformance" / "config"


def setting(case: Path, canaries: dict) -> dict:
    text = case.with_suffix(".json").read_text(encoding="utf-8")
    return json.loads(re.sub(r"\{(canary\d+)\}", lambda m: canaries.setdefault(m.group(1), "canary-" + secrets.token_hex(8)), text))


def prepare(root: Path, data: dict):
    for rel, text in data.get("files", {}).items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text, encoding="utf-8", newline="")
    if "dotenv" in data:
        p = root / ".env"
        p.write_text(data["dotenv"], encoding="utf-8", newline="")
        os.chmod(p, int(data.get("dotenv_mode", "0600"), 8))


def judge(backend: str, data: dict, proc: subprocess.CompletedProcess) -> list:
    out, err = proc.stdout.decode("utf-8", "replace"), proc.stderr.decode("utf-8", "replace")
    problems = []
    if proc.returncode != data["exit"]:
        problems.append(f"{backend}: exit {proc.returncode}, expected {data['exit']}; stderr {err[-600:]!r}")
    lines = out.splitlines()
    if lines != data["stdout"]:
        problems.append(f"{backend}: printed {lines!r}, expected {data['stdout']!r}")
    for want in data.get("stderr_contains", []):
        if want not in err:
            problems.append(f"{backend}: standard error lacks {want!r}: {err[-600:]!r}")
    if "payload" in data:
        # the failure record's payload, parsed from whichever line carries it (`failure-record: {...}` on the VM)
        records = []
        for line in err.splitlines():
            if "{" in line:
                try:
                    records.append(json.loads(line[line.index("{"):]))
                except ValueError:
                    pass
        # every runtime-failure record (the VM writes it twice) is the row's failure: its one expected code, and
        # its payload; another JSON line carrying the payload does not stand in for it (D-1306)
        code = next(w for w in data["stderr_contains"] if re.fullmatch(r"[a-z_]+\.[a-z_]+", w))
        failures = [r for r in records if isinstance(r, dict) and r.get("kind") == "runtime-failure"]
        if not failures or any(r.get("code") != code or r.get("payload") != data["payload"] for r in failures):
            problems.append(f"{backend}: no single failure {code} with payload {data['payload']!r}: {err[-600:]!r}")
    for secret in data.get("absent", []):
        for stream, text in (("standard output", out), ("standard error", err)):
            if secret in text:
                problems.append(f"{backend}: the secret {secret[:6]}... appears in its {stream}")
    return problems


def environment(dev: Path, data: dict) -> dict:
    """One case's roots and modes; invalid roots must never be created by a backend."""
    prepare(dev, data)
    temporary = dev / "tmp"
    temporary.mkdir()
    env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "TMPDIR": str(temporary),
           "FORTIS_DEV_ROOT": str(dev), **data.get("env", {})}
    mode = data.get("dev_root")
    if mode == "fresh":
        env.pop("FORTIS_DEV_ROOT", None)
    elif mode == "empty":
        env["FORTIS_DEV_ROOT"] = ""
    elif mode in {"missing", "file", "dangling", "relative", "link"}:
        configured = dev / "configured"
        if mode == "file": configured.write_text("keep", encoding="utf-8", newline="")
        elif mode == "dangling": configured.symlink_to(dev / "absent-target")
        elif mode == "link": configured.symlink_to(dev, target_is_directory=True)
        env["FORTIS_DEV_ROOT"] = "." if mode == "relative" else str(configured)
    parent = data.get("tmpdir")
    if parent == "missing":
        env["TMPDIR"] = str(temporary / "missing")
    elif parent == "file":
        target = temporary / "file"
        target.write_text("keep", encoding="utf-8", newline="")
        env["TMPDIR"] = str(target)
    elif parent == "readonly":
        temporary.chmod(0o555)
    elif parent == "empty":
        env["TMPDIR"] = ""
    for rel in data.get("directories", []):
        (dev / rel).mkdir(exist_ok=True)
    for rel, target in data.get("links", {}).items():
        (dev / rel).symlink_to(target)
    for rel, mode in data.get("modes", {}).items():
        (dev / rel).chmod(int(mode, 8))
    if "root" in data:
        env["FORTIS_DEV_ROOT"] = str(dev / data["root"])
    return env


class Racer:
    """D-1305: swaps symbolic links into a running program's paths until stopped, then puts each path back."""

    def __init__(self, dev: Path, swaps: list):
        self.dev, self.swaps, self.stop = dev, swaps, threading.Event()
        self.thread = threading.Thread(target=self.run, daemon=True)

    def steps(self, swap: dict) -> list:
        dev = self.dev
        target = dev / swap["target"]
        if "link" in swap:
            entry, spare = dev / swap["link"], dev / (swap["link"] + ".racing")
            return [lambda: spare.symlink_to(target), lambda: os.replace(spare, entry), lambda: entry.unlink()]
        if "file" in swap:
            entry, spare = dev / swap["file"], dev / (swap["file"] + ".racing")
            return [lambda: spare.symlink_to(target), lambda: os.replace(spare, entry),
                    lambda: spare.write_text(swap["text"], encoding="utf-8", newline=""), lambda: os.replace(spare, entry)]
        entry, real = dev / swap["directory"], dev / (swap["directory"] + ".real")
        return [lambda: os.rename(entry, real), lambda: entry.symlink_to(target, target_is_directory=True),
                lambda: entry.unlink(), lambda: os.rename(real, entry)]

    def run(self):
        steps = [step for swap in self.swaps for step in self.steps(swap)]
        while not self.stop.is_set():
            for step in steps:
                try:
                    step()
                except OSError:
                    pass

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *exc):
        self.stop.set()
        self.thread.join(timeout=60)
        for swap in self.swaps:
            if "directory" in swap:
                entry, real = self.dev / swap["directory"], self.dev / (swap["directory"] + ".real")
                if entry.is_symlink(): entry.unlink()
                if real.is_dir() and not entry.exists(): os.rename(real, entry)
            else:
                spare = self.dev / ((swap.get("link") or swap["file"]) + ".racing")
                if spare.is_symlink() or spare.exists(): spare.unlink()


def filesystem_result(dev: Path, data: dict) -> list:
    problems = []
    for rel in data.get("still_absent", []):
        if os.path.lexists(dev / rel): problems.append(f"unexpectedly created {rel}")
    for rel, want in data.get("unchanged", {}).items():
        if (dev / rel).read_text(encoding="utf-8") != want: problems.append(f"changed {rel}")
    if data.get("dev_root") in {"link", "dangling"}:
        link = dev / "configured"
        target = dev if data["dev_root"] == "link" else dev / "absent-target"
        if not link.is_symlink() or link.readlink() != target:
            problems.append("changed the configured root symlink")
    if data.get("dev_root") in {"fresh", "empty"} and "tmpdir" not in data:
        # the backend made its root under the case's TMPDIR and removes it when the run ends (D-1298)
        left = sorted(p.name for p in (dev / "tmp").iterdir())
        if left: problems.append(f"left its development root under TMPDIR: {left}")
    if data.get("tmpdir") in {"missing", "readonly", "file", "empty"}:
        if list(dev.glob("fortis-dev-*")): problems.append("allocated in the working directory")
        if data["tmpdir"] != "empty" and (dev / "default-tmp").is_dir() and any((dev / "default-tmp").iterdir()):
            problems.append("allocated under the platform default instead of the selected TMPDIR")
    return problems


_PRIVATE_TMP: list = []


def private_tmp(scratch: Path) -> bool:
    """Whether a case can have a /tmp of its own: an unprivileged user and mount namespace (`unshare -Ur -m`), which
    macOS lacks and Ubuntu's AppArmor can refuse. Without one a TMPDIR case still judges every backend's output and its
    own directory, but cannot see a root made under the platform's /tmp; the report says so."""
    if not _PRIVATE_TMP:
        probe = scratch / "private-tmp-probe"
        probe.mkdir()
        try:
            _PRIVATE_TMP.append(subprocess.run(["unshare", "-Ur", "-m", "--propagation", "private", "sh", "-c", 'mount --bind "$1" /tmp && exec setpriv --bounding-set=-all --inh-caps=-all --ambient-caps=-all true', "sh", str(probe)],
                                               capture_output=True, timeout=30).returncode == 0)
        except (OSError, subprocess.TimeoutExpired):
            _PRIVATE_TMP.append(False)
    return _PRIVATE_TMP[0]


def check(root: Path = ROOT, binary=None, only=None) -> list:
    binary = str(binary or root / "compiler/target/release/fortisc")
    rows = []
    (root / "build").mkdir(exist_ok=True)
    # Outside /tmp: the TMPDIR cases replace /tmp in their child mount namespace.
    with tempfile.TemporaryDirectory(prefix="fortis-config-", dir=root / "build") as temporary:
        tmp = Path(temporary)
        for case in sorted(CASES.glob("*.ft")):
            if only and not case.stem.startswith(only): continue
            canaries: dict = {}
            data = setting(case, canaries)
            native = tmp / (case.stem + ".exe")
            # a backend a setting leaves out names why (`"skip": {"native": "..."}`); the report says so on every run
            skip = dict(data.get("skip", {}))
            if data.get("skip_root") and hasattr(os, "geteuid") and os.geteuid() == 0:
                skip.update({b: "permission case skipped: root can bypass file modes" for b in ("interpreter", "vm", "native")})
            if os.name == "nt" and (data.get("modes") or data.get("tmpdir") == "readonly"):
                # chmod sets only the read-only attribute there, which refuses no read and no directory's entries
                skip.update({b: "permission case skipped: Windows has no POSIX file modes (D-2211)"
                             for b in ("interpreter", "vm", "native")})
            problems = []
            if "native" not in skip:
                built = subprocess.run([binary, "build", str(case), "--out", str(native)], cwd=root, capture_output=True, timeout=300)
                problems = [] if built.returncode == 0 else [f"native: the build failed: {built.stdout[-800:]!r} {built.stderr[-800:]!r}"]
            commands = {"interpreter": [sys.executable, "-I", str(root / "interpreter/run.py"), str(case)],
                        "vm": [binary, "vm", str(case), "--stdout", "--"]}
            if not problems and "native" not in skip:
                commands["native"] = [str(native)]
            commands = {b: c for b, c in commands.items() if b not in skip}
            for backend, why in sorted(skip.items()):
                print(f"config {case.stem}: {backend} left out: {why}", flush=True)
            for backend, command in commands.items():
                dev = tmp / f"{case.stem}-{backend}"
                dev.mkdir()
                env = environment(dev, data)
                command = list(command)
                own_root = env.get("FORTIS_DEV_ROOT", "") == ""
                if own_root and not private_tmp(tmp):
                    print(f"config {case.stem}: {backend} runs without a private /tmp (no unprivileged user namespace), so a root made there goes unseen", flush=True)
                elif own_root:
                    default_tmp = dev / "default-tmp"
                    default_tmp.mkdir()
                    # where TMPDIR names a usable parent, the platform's /tmp is read-only: a backend that ignored
                    # TMPDIR fails there, rather than passing once native code has removed its root (D-1306)
                    if "tmpdir" not in data: default_tmp.chmod(0o555)
                    # Drop namespace-root privileges before the probe, so mode 0555 still refuses writes.
                    command = ["unshare", "-Ur", "-m", "--propagation", "private", "sh", "-c",
                               'mount --bind "$1" /tmp || exit; shift; exec setpriv --bounding-set=-all --inh-caps=-all --ambient-caps=-all "$@"', "sh", str(default_tmp)] + command
                exposition = tmp / f"{case.stem}-{backend}.metrics"
                if "metrics" in data:
                    env["FORTIS_METRICS_FILE"] = str(exposition)
                umask = int(data["umask"], 8) if "umask" in data else -1
                # where the backend makes its own root, the working directory is read-only, so a root made there
                # instead of under TMPDIR fails even though native code removes its root before the check looks
                if own_root: dev.chmod(0o555)
                if "race" in data:
                    with Racer(dev, data["race"]):
                        proc = subprocess.run(command + data.get("args", []), cwd=dev, env=env, capture_output=True, timeout=300, umask=umask)
                else:
                    proc = subprocess.run(command + data.get("args", []), cwd=dev, env=env, capture_output=True, timeout=300, umask=umask)
                if own_root: dev.chmod(0o700)
                if (dev / "default-tmp").is_dir(): (dev / "default-tmp").chmod(0o700)
                problems += judge(backend, data, proc)
                # Make permission fixtures removable even after a failed run.
                for rel in data.get("modes", {}): (dev / rel).chmod(0o700)
                (dev / "tmp").chmod(0o700)
                problems += [f"{backend}: {p}" for p in filesystem_result(dev, data)]
                if "metrics" in data:
                    # the registry's exposition when the program ended (R12; X-908), the same on every backend
                    got = exposition.read_text(encoding="utf-8").splitlines() if exposition.exists() else None
                    if got != data["metrics"]:
                        problems.append(f"{backend}: metrics {got!r}, expected {data['metrics']!r}")
            if data["exit"] == 0 and data.get("args"):
                # `fortisc native FILE -- ARGS` passes the program its arguments, as `vm` does (D-1046)
                dev = tmp / f"{case.stem}-native-command"
                dev.mkdir()
                prepare(dev, data)
                env = {"PATH": os.environ.get("PATH", "/usr/bin:/bin"), "FORTIS_DEV_ROOT": str(dev), **data.get("env", {})}
                proc = subprocess.run([binary, "native", str(case), "--"] + data["args"], cwd=root, env=env, capture_output=True, timeout=600)
                observed = next((l[len("observed: "):] for l in proc.stdout.decode("utf-8", "replace").splitlines() if l.startswith("observed: ")), None)
                if observed != "|".join(data["stdout"]):
                    problems.append(f"fortisc native -- ARGS: observed {observed!r}, expected {'|'.join(data['stdout'])!r}")
            # the row names its fixture as every other row does, relative to the checkout with `/` (D-2200)
            rows.append({"path": case.relative_to(root).as_posix(), "kind": "config", "agree": not problems, "problems": problems, "audit": ""})
            print(f"config {case.stem}: {'agree' if not problems else 'DISAGREE'} on {len(commands)} backends", flush=True)
    return rows


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    b = sys.argv[sys.argv.index("--binary") + 1] if "--binary" in sys.argv else None
    only = sys.argv[sys.argv.index("--case") + 1] if "--case" in sys.argv else None
    found = check(binary=b, only=only)
    for r in found:
        for p in r["problems"]:
            print(f"  {r['path']}: {p}")
    sys.exit(0 if all(r["agree"] for r in found) else 1)
