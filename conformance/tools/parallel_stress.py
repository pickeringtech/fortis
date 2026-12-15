"""Packages of many modules checked on several threads again and again: every run gives the serial check's bytes.

    python3 -I conformance/tools/parallel_stress.py [--runs N] [--lines L] [--threads J] [--json]

`fortisc check` checks a package's modules on several threads (fortis_types::check, `check_threads`). This tool looks
for races between them. Its packages, under build/parallel-stress/, are made from the PROG-NFR-04 check workload
(benchmarks/check_workload.py, L non-blank lines, 50,000 by default):

- `stress.workload`, its modules as one package of independent modules, which it accepts;
- `stress.lints`, the same modules each importing the next one as `next` and never using it: an import cycle through
  every module, and one unused-import warning (E-NAM-007) for each, which the threads collect apart and the check
  gives in the modules' order;
- `stress.errors`, the same with a function in every module whose result is not its type: an error (E-TYP-040) in
  each module, so a refused package (exit 1);

and examples/apps/ledger, whose 17 modules import one another. Each is checked once on one thread (FORTIS_JOBS=1,
the serial check) and then N times (10 by default) on J threads (FORTIS_JOBS=J, 8 by default; fortisc takes at most
the cores it may use). Every run's standard output, standard error and exit status must be the serial run's, byte
for byte: a race that changed a record, its order or its words shows as a difference in some run. The serial run must
give what each package is made to give (its status, and a record for each module where it gives one). Each package's
serial and parallel wall times are printed beside the host's cores and load. Exit 0 only if every run agrees.
"""
import json
import os
import shutil
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
FORTISC = os.path.join(ROOT, "compiler", "target", "release", "fortisc" + (".exe" if os.name == "nt" else ""))


def option(argv, name, default):
    return int(argv[argv.index(name) + 1]) if name in argv else default


def workload_packages(lines):
    """The check workload of `lines` lines as the three packages the docstring names, each as (its directory, the exit
    status and the number of records its check gives)."""
    out = os.path.join(ROOT, "build", "parallel-stress")
    files = os.path.join(out, "workload")
    subprocess.run([sys.executable, "-I", os.path.join(ROOT, "benchmarks", "check_workload.py"), "--lines", str(lines), "--out", files], check=True, capture_output=True, timeout=600)
    names = sorted(n for n in os.listdir(files) if n.endswith(".ft"))
    made = []
    for package, status, records in (("stress.workload", 0, 0), ("stress.lints", 0, len(names)), ("stress.errors", 1, len(names))):
        directory = os.path.join(out, package)
        shutil.rmtree(directory, ignore_errors=True)
        os.makedirs(os.path.join(directory, "src"))
        with open(os.path.join(directory, "project.yaml"), "w", encoding="utf-8", newline="") as f:
            f.write(f"name: {package}\nversion: 1.0.0\n")
        for i, name in enumerate(names):
            text = open(os.path.join(files, name), encoding="utf-8").read()
            if package != "stress.workload":
                # the module's first line is its comment: the import goes after it, before every declaration
                comment, rest = text.split("\n\n", 1)
                text = f"{comment}\n\nimport {package}.{names[(i + 1) % len(names)][:-3]} as next\n\n{rest}"
            if package == "stress.errors":
                text += '\nexport pure func wrong() Int => "text"\n'
            with open(os.path.join(directory, "src", name), "w", encoding="utf-8", newline="") as f:
                f.write(text)
        made.append((directory, status, records))
    return made


def check(package, jobs):
    t0 = time.perf_counter()
    r = subprocess.run([FORTISC, "check", "--format", "json", package], capture_output=True, cwd=ROOT, timeout=3600, env={**os.environ, "FORTIS_JOBS": str(jobs)})
    return (r.returncode, r.stdout, r.stderr), time.perf_counter() - t0


def cores():
    return len(os.sched_getaffinity(0)) if hasattr(os, "sched_getaffinity") else (os.cpu_count() or 1)


def main(argv):
    runs, lines, threads = option(argv, "--runs", 10), option(argv, "--lines", 50000), option(argv, "--threads", 8)
    load = os.getloadavg()[0] if hasattr(os, "getloadavg") else None
    print(f"{cores()} cores, load {load if load is None else round(load, 1)}; {runs} runs on {threads} threads against one serial run")
    rows, ok = [], True
    for package, status, records in workload_packages(lines) + [(os.path.join(ROOT, "examples", "apps", "ledger"), 0, 0)]:
        name = os.path.relpath(package, ROOT).replace(os.sep, "/")
        modules = sum(1 for d, _, fs in os.walk(package) for f in fs if f.endswith(".ft"))
        serial, serial_s = check(package, 1)
        times, differ = [], []
        for i in range(runs):
            got, seconds = check(package, threads)
            times.append(seconds)
            if got != serial:
                differ.append(i + 1)
        # what the package is made to give: else it was not checked as it was meant to be
        agrees = not differ and serial[0] == status and serial[1].count(b"\n") == records
        ok &= agrees
        row = {"package": name, "modules": modules, "records": serial[1].count(b"\n"), "status": serial[0], "runs": runs, "threads": threads,
               "serial_s": round(serial_s, 3), "parallel_median_s": round(statistics.median(times), 3), "parallel_min_s": round(min(times), 3),
               "parallel_max_s": round(max(times), 3), "differing_runs": differ}
        rows.append(row)
        print(f"{'PASS' if agrees else 'FAIL'} {name}: {modules} modules, {row['records']} records, status {serial[0]}; serial {serial_s:.2f} s, "
              f"{threads} threads median {row['parallel_median_s']:.2f} s (min {row['parallel_min_s']:.2f}, max {row['parallel_max_s']:.2f})"
              + (f"; runs {differ} differ from the serial check" if differ else f"; all {runs} runs equal the serial check"))
    if "--json" in argv:
        os.makedirs(os.path.join(ROOT, "build"), exist_ok=True)
        with open(os.path.join(ROOT, "build", "parallel-stress.json"), "w", encoding="utf-8", newline="") as f:
            json.dump({"cores": cores(), "load": load, "rows": rows}, f, indent=1)
    print("parallel stress: " + ("OK" if ok else "FAILED"))
    return 0 if ok else 1


if __name__ == "__main__":
    sys.path.insert(0, HERE)
    import hosttext  # noqa: E402  (UTF-8 and LF on every host; D-2202)
    hosttext.utf8_stdio()
    sys.exit(main(sys.argv[1:]))
