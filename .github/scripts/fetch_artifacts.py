#!/usr/bin/env python3
"""Fetch artifacts that other jobs of this workflow run have published, each into a folder of its own name (downloads.yml
and images.yml).

    python3 -I .github/scripts/fetch_artifacts.py --into DIR NAME... [--deadline SECONDS]

GitHub's artifact storage refuses now and then for some minutes (D-2297), so a download that fails is asked for again, up to
five times with a growing wait. The deadline (25 minutes by default) is for all of it together. Either every artifact arrives or the
script fails. It needs GH_TOKEN, GITHUB_REPOSITORY and GITHUB_RUN_ID, which a workflow job has.
"""
import argparse
import os
import shutil
import subprocess
import sys
import time


def gh(args, timeout):
    try:
        r = subprocess.run(["gh"] + args, capture_output=True, text=True, timeout=timeout)
        return r.returncode, (r.stderr.strip() or r.stdout.strip())
    except subprocess.TimeoutExpired:
        return 124, f"gh {' '.join(args[:2])} passed its {timeout:.0f} s deadline"


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("names", nargs="+", metavar="NAME")
    ap.add_argument("--into", required=True, metavar="DIR")
    ap.add_argument("--deadline", type=int, default=1500)
    a = ap.parse_args(argv)
    repo, run, start = os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_RUN_ID"], time.monotonic()
    for name in a.names:
        dest = os.path.join(a.into, name)
        for attempt in range(1, 6):
            # a download that stopped half way leaves files behind, which the next one would refuse to replace
            shutil.rmtree(dest, ignore_errors=True)
            left = a.deadline - (time.monotonic() - start)
            if left < 1:
                print(f"fetch_artifacts: {name} did not arrive: the {a.deadline} s for all the artifacts ran out")
                return 1
            code, out = gh(["run", "download", run, "--repo", repo, "--name", name, "--dir", dest], timeout=min(900, left))
            if code == 0 and os.listdir(dest):
                break
            wait = 60 * attempt
            if attempt == 5 or time.monotonic() - start + wait > a.deadline:
                print(f"fetch_artifacts: {name} did not arrive (attempt {attempt}): {out[:300]}")
                return 1
            print(f"fetch_artifacts: {name} did not arrive (attempt {attempt}), asking again in {wait} s: {out[:200]}", flush=True)
            time.sleep(wait)
        print(f"fetch_artifacts: {name}: {', '.join(sorted(os.listdir(dest)))}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
