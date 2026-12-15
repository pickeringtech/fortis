"""Platform 5.5 (jobs and schedules; X-1410): the host's job runner on event rows: the order runs start in, the queue
bound and the slots, the retries' waits, a schedule's occurrences (skipped while one is in progress, the latest when
behind, nothing caught up), a stop, and a test's driver (`runJobs()`, `advance(by:)`) in job time.
`fortis-runtime/tests/jobs.rs` reads the same table (tests/cases/jobs/runner.json)."""
import unittest

from support import table_tests
from interpreter import jobs


def spec(d):
    return jobs.Spec(d["name"], d.get("kind", "job"), d.get("attempts", 1), d.get("backoff_ns", 1_000_000_000),
                     d.get("max_backoff_ns", 600_000_000_000), d.get("timeout_ns"), d.get("concurrency", 1),
                     d.get("queue", 1000), d.get("every_ns"), d.get("cron"))


def check(test, data, expect):
    counter = [0]

    def ids():
        counter[0] += 1
        return f"r{counter[0]}"
    core = jobs.Core([spec(s) for s in data["jobs"]], data["start"], ids)
    driver = jobs.Driver(core, data["start"])
    taken = {}
    results = []

    def scripted(script):
        at = [0]

        def execute(run):
            entry = script[min(at[0], len(script) - 1)] if script else None
            at[0] += 1
            if isinstance(entry, dict):
                for job, payload in entry.get("enqueue", []):
                    driver.enqueue(job, payload)
                entry = entry.get("result")
            if entry == "!defect":
                return jobs.DEFECT, True
            return entry, False
        return execute

    shown = lambda r: [r.name, r.attempt, r.outcome, r.code]
    for e in data["events"]:
        op = e[0]
        if op == "enqueue":
            r = driver.enqueue(e[1], e[2]) if e[3] is None else core.enqueue(e[1], e[2], e[3])
        elif op == "take":
            run = core.take(e[1])
            if run is not None:
                taken[run.id] = run
            r = None if run is None else [run.id, run.job, run.attempt, run.trigger, run.payload]
        elif op == "finish":
            ended = core.finish(taken[e[1]], e[2], e[3], len(e) > 4 and e[4])
            r = [ended.outcome, ended.failure, ended.retry_ns]
        elif op == "tick":
            r = [[x.job, x.outcome] for x in core.tick(e[1])]
        elif op == "next":
            r = core.next_event(e[1])
        elif op == "stop":
            r = [list(x) for x in core.stop()]
        elif op == "waiting":
            r = core.waiting_count(e[1])
        elif op == "running":
            r = core.running[e[1]]
        elif op == "flight":
            r = sorted(x.id for x in core.in_flight())
        elif op == "retry_wait":
            r = jobs.retry_wait(core.specs[e[1]], e[2])
        elif op == "run_jobs":
            try:
                r = [shown(x) for x in driver.run_jobs(scripted(e[1]), lambda x: x)]
            except jobs.Unfinished:
                r = jobs.UNFINISHED
        elif op == "advance":
            try:
                r = [shown(x) for x in driver.advance(e[1], scripted(e[2]), lambda x: x)]
            except jobs.Unfinished:
                r = jobs.UNFINISHED
        elif op == "now":
            r = driver.now
        else:
            raise AssertionError(f"unknown event {op}")
        results.append(r)
    test.assertEqual(results, expect["results"])


class Runner(unittest.TestCase):
    pass


table_tests(Runner, "jobs/runner.json", check)


if __name__ == "__main__":
    unittest.main()
