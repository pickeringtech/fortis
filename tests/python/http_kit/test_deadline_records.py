"""The served deadline oracle rejects body execution, missed cleanup and duplicate access records."""
import copy
import unittest
import support
import request_policy_check as policy


def records():
    rows = []
    for tag in ('nap-1', 'nap-2', 'block-deadline', 'recursive-deadline', 'cpu-deadline', 'sync-cpu-deadline', 'lock-deadline', 'sleep-deadline'):
        rows.append(dict(kind='access', request=tag, status=503, timeout=True))
    messages = {
        'nap-1': ['nap start', 'nap defer', 'handler finished after request deadline'],
        'block-deadline': ['block defer'], 'recursive-deadline': ['recursive defer'],
        'block-control': ['block joined', 'block defer'],
        'cpu-deadline': ['cpu defer', 'handler finished after request deadline'],
        'sync-cpu-deadline': ['sync cpu defer', 'handler finished after request deadline'],
    }
    for intrinsic in ('lock', 'sleep'):
        messages[intrinsic + '-deadline'] = [intrinsic + ' start', intrinsic + ' defer', 'handler finished after request deadline']
        messages[intrinsic + '-control'] = [intrinsic + ' ' + suffix for suffix in ('start', 'joined', 'defer')]
    for tag, messages in messages.items():
        rows.extend(dict(kind='log', request=tag, message=m) for m in messages)
    return rows


class DeadlineRecords(unittest.TestCase):
    def test_only_the_holding_request_may_start(self):
        policy.deadline_records(records())
        rows = records()
        for row in rows:
            if row['request'].startswith('nap-'):
                row['request'] = 'nap-2' if row['request'] == 'nap-1' else 'nap-1'
        with self.assertRaises(AssertionError):
            policy.deadline_records(rows)

    def test_rejects_each_review_symptom(self):
        for tag, message in [('nap-2', 'nap start'), ('nap-2', 'handler finished after request deadline'),
                             ('lock-deadline', 'lock joined'), ('sleep-deadline', 'sleep joined'),
                             ('block-deadline', 'block joined'), ('recursive-deadline', 'recursive joined')]:
            with self.subTest(tag=tag, message=message), self.assertRaises(AssertionError):
                policy.deadline_records(records() + [dict(kind='log', request=tag, message=message)])
        rows = records()
        with self.assertRaises(AssertionError):
            policy.deadline_records(rows + [copy.copy(rows[0])])
        with self.assertRaises(AssertionError):
            policy.deadline_records([r for r in rows if r.get('message') != 'block defer'])

    def test_intrinsic_deadline_cases_request_controls_and_expired_awaits(self):
        from unittest.mock import patch
        requests = []
        def ask(_running, path, _headers=None):
            requests.append(path)
            control = path.endswith('/0') or path == '/ready'
            body = '4' if path == '/deadline-block/0' else '1' if control else '{"code":"http.timeout"}'
            return (200 if control else 503), {}, body
        # the holding request has started, so the queued one is sent (D-1584); each request past its deadline has
        # logged its handler's end, which the next request waits for (request_policy_check.settled)
        ended = [('nap-1', 'nap start'), ('nap-1', 'handler finished after request deadline'), ('block-deadline', 'block defer'),
                 ('lock-deadline', 'handler finished after request deadline'), ('sleep-deadline', 'handler finished after request deadline'),
                 ('recursive-deadline', 'recursive defer'), ('cpu-deadline', 'handler finished after request deadline'),
                 ('sync-cpu-deadline', 'handler finished after request deadline')]

        class Running:
            class proc:
                poll = staticmethod(lambda: None)
            output = staticmethod(lambda: [f'{{"kind": "log", "request": "{tag}", "message": "{message}"}}' for tag, message in ended])
        with patch.object(policy, 'ask', side_effect=ask):
            result = policy.deadline_cases(Running, 'native')
        for intrinsic in ('lock', 'sleep'):
            self.assertIn(f'/deadline-{intrinsic}/0', requests)
            self.assertIn(f'/deadline-{intrinsic}/400000000', requests)
            self.assertIn(intrinsic + '-deadline', result)
