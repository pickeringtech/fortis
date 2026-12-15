"""The cron text of `@schedule(cron:)` (Platform 5.5; X-1410): checker/cron.py's verdicts, messages and next occurrences
over tests/cases/jobs/cron.json, which fortis-runtime's `cron` runs too."""
import datetime
import unittest

from support import table_tests, forall

from checker import cron


def seconds(text):
    return int(datetime.datetime.strptime(text, "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=datetime.timezone.utc).timestamp())


def shown(t):
    return datetime.datetime.fromtimestamp(t, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def check(test, data, expect):
    found = cron.check(data["text"])
    if "next" not in expect:
        test.assertEqual(found, (expect["field"], expect["message"]))
        return
    test.assertIsNone(found)
    c, t, out = cron.parse(data["text"]), seconds(data["from"]), []
    for _ in expect["next"]:
        t = cron.next_after(c, t)
        out.append(shown(t))
    test.assertEqual(out, expect["next"])


class CronTable(unittest.TestCase):
    pass


table_tests(CronTable, "jobs/cron.json", check)


class Occurrences(unittest.TestCase):
    @forall(lambda r: (r.randrange(0, 60), r.randrange(0, 24), r.randrange(-10**9, 4 * 10**9)))
    def test_next_is_the_first_matching_minute_after(self, value):
        minute, hour, start = value
        c = cron.parse(f"{minute} {hour} * * *")
        t = cron.next_after(c, start)
        self.assertGreater(t, start)
        self.assertLessEqual(t - start, 86400)
        self.assertEqual((t % 86400) // 60, hour * 60 + minute)

    @forall(lambda r: (r.randrange(1, 100000), r.randrange(-10**9, 4 * 10**9)))
    def test_every_is_epoch_aligned(self, value):
        every, start = value
        t = cron.next_every(every, start)
        self.assertEqual(t % every, 0)
        self.assertTrue(start < t <= start + every)
