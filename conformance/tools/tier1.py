#!/usr/bin/env python3
"""Offline tier-1 preparation and host verification (X-963, X-1241, X-1348).

`--mode probe` checks the cross targets using installed SDKs only (Windows too, which
is no tier-1 host: X-1348). Missing prerequisites are unavailable evidence, with exit 2.
`--mode build` builds the toolchain on the current host and runs every Cargo test
(macOS ARM64's verification); `--mode quick` runs its quick tier (Linux ARM64's).
Every command has a deadline and a log under build/tier1. No target, image or
package is downloaded.
"""
import argparse
from datetime import date
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
TARGETS = ("aarch64-apple-darwin", "x86_64-pc-windows-msvc", "aarch64-unknown-linux-gnu")


def command(argv, log, seconds, cwd=ROOT, host=None):
    """Record a command's exit, timeout or missing executable without losing its output. On Windows `PYTHON` names
    this interpreter, the one the Rust tests start (fortis_testkit::process::python; D-1770, X-1231), since a Windows
    installation of Python has no `python3`."""
    log.parent.mkdir(parents=True, exist_ok=True)
    # unbuffered, so that a command stopped at its deadline or cancelled leaves what it had printed in its log; the
    # unit suite's per-module progress goes beside the logs (D-2181)
    env = dict(os.environ, CARGO_NET_OFFLINE="true", PYTHONUTF8="1", PYTHONUNBUFFERED="1",
               FORTIS_UNIT_PROGRESS=str(log.parent / "unit-progress.txt"))
    if (sys.platform if host is None else host) == "win32":
        env["PYTHON"] = sys.executable
    with log.open("w", encoding="utf-8") as output:
        try:
            result = subprocess.run(list(map(str, argv)), cwd=cwd, env=env,
                                    stdout=output, stderr=subprocess.STDOUT, timeout=seconds)
            code = result.returncode
            status = "pass" if code == 0 else "fail"
        except subprocess.TimeoutExpired:
            code, status = 124, "timeout"
        except OSError as error:
            output.write(str(error) + "\n")
            code, status = 127, "unavailable"
    return {"command": list(map(str, argv)), "status": status, "exit": code,
            "log": log.relative_to(ROOT).as_posix(), "bytes": log.stat().st_size,
            "tail": log.read_text(encoding="utf-8", errors="replace").splitlines()[-8:]}


def classify_cross(row):
    """Missing target libraries/SDKs are different from a compiler error in Fortis."""
    text = "\n".join(row["tail"])
    if row["status"] == "fail" and any(x in text for x in (
            "can't find crate for `std`", "can't find crate for `core`",
            "target may not be installed", "failed to find tool", "No such file or directory",
            "failed to find a Windows SDK", "unable to find SDK")):
        row["status"] = "unavailable"
    return row


def probe(folder):
    rows = []
    for target in TARGETS:
        row = command(["cargo", "check", "--workspace", "--all-targets", "--offline", "--locked", "--target", target],
                      folder / f"{target}.log", 1800, ROOT / "compiler")
        # A missing std diagnostic may precede the last eight lines.
        full = (ROOT / row["log"]).read_text(encoding="utf-8", errors="replace")
        original = row["tail"]
        row["tail"] = full.splitlines()
        classify_cross(row)
        row["tail"] = original
        row["target"] = target
        rows.append(row)
    qemu = shutil.which("qemu-aarch64") or shutil.which("qemu-aarch64-static")
    binary = ROOT / "compiler/target/aarch64-unknown-linux-gnu/release/fortisc"
    if qemu and binary.is_file():
        # A smoke run only. A host's full quick tier still needs its native compiler and Python.
        for name, args in (("check", ["check"]), ("vm", ["vm", "--stdout"])):
            rows.append(command([qemu, binary, *args, "examples/01_hello.ft"], folder / f"qemu-{name}.log", 120))
    else:
        rows.append({"status": "unavailable", "probe": "qemu-aarch64",
                     "reason": "no ARM64 fortisc executable is installed" if qemu else "qemu-aarch64 is not installed"})
    return rows


# The quick tier's deadline on a host: Linux ARM64's two vCPUs ran it past 9,000 s at v1.0.0-rc.1's round 3, 12,000 s
# of steps two at a time (D-2193); tier1.yml's job allows 270 minutes.
QUICK_SECONDS = 14400
# the build's deadline on a host, and the Cargo tests' (`--mode build`)
BUILD_SECONDS = 5400


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("probe", "build", "quick"), default="probe")
    args = parser.parse_args(argv)
    folder = ROOT / "build/tier1"
    folder.mkdir(parents=True, exist_ok=True)
    if os.environ.get("GITHUB_ACTIONS") == "true" and date.today() < date(2026, 12, 1):
        print("tier1: unavailable: Actions verification starts in December 2026")
        return 2
    if args.mode == "probe":
        rows = probe(folder)
    elif args.mode == "build":
        rows = []
        for check, argv, where in (("cargo-build", ["cargo", "build", "--release", "--offline", "--locked"], ROOT / "compiler"),
                                   ("cargo-test", [sys.executable, "-I", "conformance/tools/cargo_tests.py"], ROOT)):
            rows.append(dict(command(argv, folder / f"{check}.log", BUILD_SECONDS, where), check=check))
            if rows[-1]["status"] != "pass":
                break
    else:
        rows = [command([sys.executable, "-I", "conformance/tools/gate.py", "--tier", "quick", "--jobs", "auto",
                         "--json", "build/tier1/gate.json"], folder / "quick.log", QUICK_SECONDS)]
    verdict = "FAIL" if any(r["status"] in ("fail", "timeout") for r in rows) else (
        "UNAVAILABLE" if any(r["status"] == "unavailable" for r in rows) else "PASS")
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, timeout=30, encoding="utf-8").stdout.strip()
    report = {"schema": "fortis.tier1/v1", "mode": args.mode, "host": platform.platform(), "commit": commit,
              "system": platform.system(), "machine": platform.machine(), "verdict": verdict, "checks": rows}
    (folder / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8", newline="")
    for row in rows:
        print(row.get("target", row.get("probe", "command")), row["status"], row.get("reason", row.get("log", "")), flush=True)
    print(f"tier1: {verdict} ({args.mode}); cross-checks and smoke runs are not host verification")
    return {"PASS": 0, "FAIL": 1, "UNAVAILABLE": 2}[verdict]


if __name__ == "__main__":
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
