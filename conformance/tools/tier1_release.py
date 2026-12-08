#!/usr/bin/env python3
"""Read the tier-1 hosts' evidence before release.yml can pass.

This never dispatches a workflow. Every wait has a deadline; only a successful tier1.yml run at this commit with
each host's passing report satisfies X-1348: Linux ARM64's of the quick tier, and macOS ARM64's of the build and every
Cargo test. The run is the tag's own, or one by hand on every host in its release mode at the same commit, whose
reports are the same evidence (X-1346). `--existing` says whether such a run exists already, for tier1.yml's plan: a
candidate's tag then starts no host.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[2]


# each host, and the mode of tier1.py that verifies it (X-1348); both are ARM64
HOSTS = {"linux": "quick", "macos": "build"}


def verify(folder, commit):
    errors = []
    for host, mode in HOSTS.items():
        artifact = folder / f"tier1-{host}"
        try:
            report = json.loads((artifact / "report.json").read_text(encoding="utf-8"))
            gate = json.loads((artifact / "gate.json").read_text(encoding="utf-8")) if mode == "quick" else None
        except (OSError, ValueError) as error:
            errors.append(f"{host}: missing or unreadable evidence: {error}")
            continue
        if (report.get("verdict"), report.get("mode"), report.get("commit")) != ("PASS", mode, commit):
            errors.append(f"{host}: requires a passing {mode} report at {commit}")
        if report.get("machine", "").lower() not in ("aarch64", "arm64"):
            errors.append(f"{host}: wrong architecture {report.get('machine')}")
        if mode == "build":
            checks = {c.get("check"): c.get("status") for c in report.get("checks", [])}
            if checks != {"cargo-build": "pass", "cargo-test": "pass"}:
                errors.append(f"{host}: the build or the Cargo tests did not pass: {checks}")
            continue
        if (gate.get("verdict"), gate.get("tier"), gate.get("commit")) != ("PASS", "quick", commit):
            errors.append(f"{host}: requires a passing quick gate at {commit}")
        passed = {s["step"] for s in gate.get("steps", []) if s.get("status") == "pass"}
        if not {"unit", "cargo-build-release", "cargo-test", "execute", "vm", "native", "parity"} <= passed:
            errors.append(f"{host}: core behavioural or Cargo evidence is missing")
    return errors


def gh(*args):
    return subprocess.run(["gh", *args], check=True, capture_output=True, text=True, timeout=60, encoding="utf-8").stdout


def runs_at(repo, commit):
    """tier1.yml's runs at COMMIT, newest first."""
    return json.loads(gh("run", "list", "--repo", repo, "--workflow", "tier1.yml", "--commit", commit,
                         "--json", "databaseId,status,conclusion,event", "--limit", "20"))


def evidence(repo, commit, row):
    """The verification errors of a completed successful run's host reports (an empty list: they hold)."""
    folder = ROOT / "build/tier1-release" / str(row["databaseId"])
    folder.mkdir(parents=True, exist_ok=True)
    try:
        gh("run", "download", str(row["databaseId"]), "--repo", repo, "--pattern", "tier1-*", "--dir", str(folder))
    except subprocess.CalledProcessError as error:
        return [f"run {row['databaseId']}: no host reports to download ({(error.stderr or '').strip()[:200]})"]
    return verify(folder, commit)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seconds", type=int, default=9000)
    parser.add_argument("--existing", action="store_true",
                        help="exit 0 when a completed run at this commit already holds the evidence, 1 when none does")
    args = parser.parse_args(argv)
    commit, repo = os.environ["GITHUB_SHA"], os.environ["GITHUB_REPOSITORY"]
    judged = {}

    def holding(rows):
        """The first completed successful run whose reports verify, judging each run once."""
        for row in rows:
            if row["status"] == "completed" and row["conclusion"] == "success":
                if row["databaseId"] not in judged:
                    judged[row["databaseId"]] = evidence(repo, commit, row)
                if not judged[row["databaseId"]]:
                    return row
        return None

    if args.existing:
        row = holding(runs_at(repo, commit))
        print(f"tier1 release: run {row['databaseId']} ({row['event']}) holds every tier-1 host's passing report at this commit"
              if row else "tier1 release: no run at this commit holds the evidence yet")
        return 0 if row else 1
    deadline = time.monotonic() + args.seconds
    last = "no tier1.yml run at this commit"
    while time.monotonic() < deadline:
        rows = runs_at(repo, commit)
        row = holding(rows)
        if row:
            print(f"tier1 release: PASS (run {row['databaseId']}, {row['event']}: every tier-1 host's report at this commit)")
            return 0
        if rows:
            top = rows[0]
            last = f"run {top['databaseId']} ({top['event']}): {top['status']}, {top['conclusion']}"
            if all(r["status"] == "completed" for r in rows):
                # nothing is running that could still produce the evidence
                errors = [e for r in rows for e in judged.get(r["databaseId"], [f"run {r['databaseId']}: {r['conclusion']}"])]
                print("tier1 release: FAIL: no run at this commit holds every tier-1 host's passing report")
                print("\n".join(errors))
                return 1
        print(f"tier1 release: waiting: {last}", flush=True)
        time.sleep(min(30, max(0, deadline - time.monotonic())))
    print(f"tier1 release: TIMEOUT after {args.seconds}s: {last}")
    return 1


if __name__ == "__main__":
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__))))
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main())
