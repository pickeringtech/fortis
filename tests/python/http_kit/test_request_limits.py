"""Request policy arithmetic and trust parsing shared with fortis-runtime."""
import time
import unittest
from support import table_tests
from interpreter import request_limits as r


def check(test, data, expect):
    kind = data['kind']
    if kind == 'bucket':
        bucket = r.Buckets(data['capacity'])
        rates = [r.Rate(**v) for v in data['rates']]
        test.assertEqual([bucket.take(k,rates,n) for k,n in data['calls']],expect)
        test.assertLessEqual(len(bucket.keys),data['capacity'])
    elif kind == 'proxy':
        got = r.forwarded(data['peer'],data['secure'],data['headers'],r.proxies(data['blocks']))
        test.assertEqual(list(got[:2]),expect)
        test.assertEqual(got[2], data.get('warning', False))
    elif kind == 'cidr':
        try: r.proxies([data['value']]); valid = True
        except ValueError: valid = False
        test.assertEqual(valid,expect)
    else: test.assertEqual(r.address_key(data['value']),expect)


class RequestLimits(unittest.TestCase):
    def test_expired_request_skips_preparation_and_bucket(self):
        from unittest.mock import Mock, patch
        from interpreter.http_host import ProgramHost
        from interpreter import dispatch as d, metrics
        fake = Mock(authenticator_value=object(), routes=[])
        req = d.Request('GET','/test',[],'')
        route = d.Route('GET','/test',[('literal','test')],limits=r.Limits(rate=r.Rate(1,1000000000)))
        host = d.Host([route],metrics.Registry(),'serving',True)
        with r.activate(time.monotonic_ns()-1), patch.object(d,'needs_caller',return_value=True):
            self.assertIsNone(ProgramHost.prepare(fake,req,'r'))
            fake.authenticate.assert_not_called()
            answer = d.preflight(host,0,route,req,None,'r',fake)
            self.assertEqual(answer.status,503)
            self.assertFalse(host.buckets)

    def test_scoped_peer(self):
        self.assertEqual(r.forwarded("fe80::1%eth0", False, [], []), ("fe80::1", False, False))

    def test_deadline_restores_outer_context(self):
        self.assertIsNone(r.remaining_ns())
        with r.activate(time.monotonic_ns()-1):
            self.assertEqual(r.remaining_ns(),0)
            with r.activate(None): self.assertIsNone(r.remaining_ns())
            self.assertEqual(r.remaining_ns(),0)
        self.assertIsNone(r.remaining_ns())

    def test_smaller_limits_and_both_rates(self):
        a,b=r.Rate(1,100),r.Rate(3,200)
        policy,rates=r.effective(r.Limits(80,200,a),r.Limits(100,50,b))
        self.assertEqual(policy,r.Limits(80,50))
        self.assertEqual(rates,[a,b])

    def test_runtime_limits_need_positive_durations(self):
        self.assertTrue(r.Limits().valid())
        self.assertFalse(r.Limits(timeout_ns=0).valid())
        self.assertFalse(r.Limits(rate=r.Rate(3,-1)).valid())

    def test_ten_thousand_key_bound(self):
        bucket=r.Buckets()
        for n in range(10001): bucket.take(str(n),[r.Rate(1,1000000000)],0)
        self.assertEqual(len(bucket.keys),10000)
        self.assertEqual(bucket.take('0',[r.Rate(1,1000000000)],0),0)


table_tests(RequestLimits,'http/request_limits.json',check)
