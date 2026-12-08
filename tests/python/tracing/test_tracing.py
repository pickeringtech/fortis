"""Trace privacy, context, sampling and bounded export (v0.5 R1/R2)."""
import json
import os
import threading
import time
import unittest
from unittest.mock import patch
from interpreter import tracing


class TracingTests(unittest.TestCase):
    def test_permit_all_is_record_stream_only(self):
        from interpreter import telemetry
        with patch.object(telemetry,'_mode',(telemetry.PERMIT_ALL,None)):
            self.assertTrue(telemetry.diagnostic_values())
            self.assertEqual(telemetry.observe('S',1,'f','success',[('private','PRIVATE')],[]),{})

    def test_partial_success_transport_counts_without_retry_or_message(self):
        from interpreter import http_client
        config=tracing.Config.read('App',{'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        with patch.object(http_client,'request',return_value=(200,[],'{"partialSuccess":{"rejectedSpans":"1","errorMessage":"PRIVATE"}}')) as send:
            processor=tracing.Processor(config)
            processor.submit({})
            processor.flush(1)
            self.assertEqual(processor.dropped,1)
            self.assertEqual(send.call_count,1)

    def test_tableless_operation_omits_span_collection(self):
        from interpreter import data
        with patch.object(tracing,'start',return_value=None) as start:
            data.Operation('CONNECT')
        self.assertEqual(start.call_args.args,('CONNECT',3,{'db.system.name':'sqlite','db.operation.name':'CONNECT'}))

    def test_non_utf8_recognised_settings_are_not_unset(self):
        for key in ('OTEL_EXPORTER_OTLP_HEADERS','OTEL_EXPORTER_OTLP_ENDPOINT','OTEL_TRACES_SAMPLER','OTEL_SERVICE_NAME'):
            with self.subTest(key=key), self.assertRaises(tracing.BadTelemetry):
                tracing.Config.read('App', {key:'invalid\udc80'})

    def test_traceparent_level_one(self):
        good = '00-' + 'ab'*16 + '-' + 'cd'*8 + '-01'
        ctx = tracing.Context.parse(good, 'vendor=opaque')
        self.assertEqual(ctx.trace, 'ab'*16)
        self.assertTrue(ctx.sampled)
        self.assertEqual(ctx.state, 'vendor=opaque')
        for bad in (good.upper(), good+'-extra', good.replace('00-', '01-', 1), good.replace('ab'*16, '00'*16), good.replace('cd'*8, '00'*8), good[:-1]+'x'):
            self.assertIsNone(tracing.Context.parse(bad, 'private'))

    def test_configuration_precedence_and_refusal_are_secret_free(self):
        env = {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1', 'OTEL_EXPORTER_OTLP_HEADERS':'authorization=PRIVATE', 'OTEL_EXPORTER_OTLP_PROTOCOL':'grpc'}
        with self.assertRaisesRegex(tracing.BadTelemetry, '^runtime.bad_telemetry$'):
            tracing.Config.read('App', env)
        env['OTEL_EXPORTER_OTLP_TRACES_PROTOCOL'] = 'http/json'
        env['OTEL_EXPORTER_OTLP_TRACES_ENDPOINT'] = 'http://localhost:2/custom'
        config = tracing.Config.read('App', env)
        self.assertEqual(config.endpoint, 'http://localhost:2/custom')
        self.assertNotIn('PRIVATE', repr(config))
        self.assertIsNone(tracing.Config.read('App', {}))
        self.assertIsNone(tracing.Config.read('App', {**env,'OTEL_SDK_DISABLED':'true'}))

    def test_samplers(self):
        parent = tracing.Context('ab'*16,'cd'*8,False,'')
        for sampler in ('always_off','traceidratio','parentbased_always_off','parentbased_traceidratio'):
            c = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1','OTEL_TRACES_SAMPLER':sampler,'OTEL_TRACES_SAMPLER_ARG':'0'})
            self.assertFalse(c.sample('ab'*16,None))
        c = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        self.assertTrue(c.sample('ab'*16,None))
        self.assertFalse(c.sample('ab'*16,parent))

    def test_span_parent_and_otlp_mapping(self):
        config = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        sent = []
        processor = tracing.Processor(config, sender=lambda body, timeout: sent.append(json.loads(body)))
        with patch.object(tracing, '_processor', processor):
            root = tracing.start('GET /items/{id}',2,{'http.response.status_code':200})
            child = tracing.start('observed',1,{'fortis.schema':'S.v1'})
            self.assertEqual(child.parent,root.context.span)
            self.assertIn(root.context.trace,child.headers()[0][1])
            tracing.finish(child, {'permitted':'[redacted]'})
            self.assertEqual(tracing.current_trace(),root.context.trace)
            tracing.finish(root)
            self.assertIsNone(tracing.current_trace())
        processor.flush(1)
        spans = sent[0]['resourceSpans'][0]['scopeSpans'][0]['spans']
        self.assertEqual(spans[0]['kind'],1)
        self.assertTrue(spans[0]['startTimeUnixNano'].isdigit())
        self.assertEqual(spans[0]['parentSpanId'],spans[1]['spanId'])
        self.assertEqual(spans[0]['attributes'][-1], {'key':'observation.permitted','value':{'stringValue':'[redacted]'}})

    def test_slow_sender_does_not_block_queue_and_flush_has_deadline(self):
        config = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        entered, release = threading.Event(), threading.Event()
        def sender(body, timeout):
            entered.set()
            release.wait(2)
        processor = tracing.Processor(config,sender=sender)
        for _ in range(512): processor.submit({})
        self.assertTrue(entered.wait(1))
        begun=time.monotonic()
        for _ in range(2200): processor.submit({})
        self.assertLess(time.monotonic()-begun, .5)
        self.assertGreaterEqual(processor.dropped,152)
        processor.flush(.01)
        self.assertFalse(processor.accepting)
        release.set()
        processor.thread.join(2)
        self.assertFalse(processor.thread.is_alive())

    def test_database_labels_never_include_values(self):
        from interpreter.data import trace_labels
        cases = [('SELECT "id" FROM "orders" WHERE "id" = ?',('SELECT','orders')),
                 ('INSERT INTO "orders" ("value") VALUES(?)',('INSERT','orders')),
                 ('UPDATE "orders" SET "value" = ?',('UPDATE','orders')),
                 ('DELETE FROM "orders" WHERE "id" = ?',('DELETE','orders')),
                 ('CREATE TABLE IF NOT EXISTS "orders" (id INTEGER)',('CREATE','orders')),
                 ('SELECT 1 AS ready',('SELECT','')),
                 ("SELECT 'PRIVATE FROM hidden'",('SELECT',''))]
        for sql, expected in cases:
            self.assertEqual(trace_labels(sql),expected)

    def test_two_heads_release_the_exporter_only_when_both_stop(self):
        config = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        sent = []
        constructor = tracing.Processor
        with patch.object(tracing, '_processor', None), patch.object(tracing.Config, 'read', return_value=config), patch.object(tracing, 'Processor', side_effect=lambda c: constructor(c, sender=lambda body, timeout: sent.append(json.loads(body)))):
            tracing.configure('App')
            processor = tracing._processor
            tracing.configure('App')
            self.assertEqual(processor.hosts, 2)
            context = tracing.Context('ab'*16,'cd'*8,True,'vendor=opaque')
            with tracing.activate(context):
                tracing.finish(tracing.start('first',1,{}))
                tracing.flush(1)
                self.assertIs(tracing._processor, processor)
                self.assertTrue(processor.accepting)
                self.assertTrue(processor.thread.is_alive())
                self.assertEqual(processor.completed, 1)
                self.assertEqual(tracing.capture(), context)
                tracing.finish(tracing.start('second',1,{}))
                tracing.flush(1)
                self.assertIsNone(tracing._processor)
                self.assertFalse(processor.thread.is_alive())
                self.assertEqual(tracing.capture(), context)
            names = [span['name'] for batch in sent for span in batch['resourceSpans'][0]['scopeSpans'][0]['spans']]
            self.assertEqual(names, ['first','second'])

    def test_intermediate_flush_timeout_preserves_other_heads_pending_spans(self):
        config = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        entered, release = threading.Event(), threading.Event()
        def sender(body, timeout):
            entered.set()
            release.wait(2)
        processor = tracing.Processor(config,sender=sender)
        try:
            for _ in range(512): processor.submit({})
            self.assertTrue(entered.wait(1))
            processor.submit({})
            before = processor.dropped
            began = time.monotonic()
            processor.force_flush(.01)
            self.assertLess(time.monotonic()-began, .5)
            self.assertTrue(processor.accepting)
            self.assertEqual(len(processor.queue), 1)
            self.assertEqual(processor.dropped, before)
            release.set()
            processor.force_flush(1)
            self.assertEqual(processor.completed, 513)
        finally:
            release.set()
            processor.flush(1)
        self.assertFalse(processor.thread.is_alive())

    def test_bad_protocol_without_endpoint_is_still_refused(self):
        with self.assertRaisesRegex(tracing.BadTelemetry, '^runtime.bad_telemetry$'):
            tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_PROTOCOL':'grpc'})

    def test_access_and_logger_correlation_is_scoped(self):
        from interpreter import records
        ctx = tracing.Context('ab'*16,'cd'*8,True)
        with tracing.activate(ctx):
            self.assertEqual(records.access('r','GET','/t',200,0)['trace'],ctx.trace)
            self.assertEqual(records.request_log('info','done','f',{},'r','/t')['trace'],ctx.trace)
        self.assertNotIn('trace', records.access('r','GET','/t',200,0))
        self.assertNotIn('trace', records.request_log('info','done','f',{},'r','/t'))

    def test_client_exchange_counts_success_failure_and_suppresses_exporter(self):
        from interpreter import http_client, metrics
        registry=metrics.Registry()
        url=http_client.parse_url('http://127.0.0.1:1234/PRIVATE?query=PRIVATE')
        with patch.object(metrics,'REGISTRY',registry), patch.object(http_client,'_exchange_untraced',return_value=(204,[],b'')):
            self.assertEqual(http_client._exchange_once(http_client.Settings(),'GET',url,[],b'',http_client._Deadline(1000000000))[0],204)
            with tracing.suppress():
                http_client._exchange_once(http_client.Settings(),'GET',url,[],b'',http_client._Deadline(1000000000))
        with patch.object(metrics,'REGISTRY',registry), patch.object(http_client,'_exchange_untraced',side_effect=http_client.Refused(http_client.TIMEOUT)):
            with self.assertRaises(http_client.Refused):
                http_client._exchange_once(http_client.Settings(),'GET',url,[],b'',http_client._Deadline(1000000000))
        text=registry.exposition()
        self.assertNotIn('PRIVATE',text)
        self.assertIn('status="204"} 1',text)
        self.assertIn('status="error"} 1',text)

    def test_policy_return_is_exactly_the_written_record(self):
        import tempfile
        from interpreter import telemetry
        with tempfile.TemporaryDirectory() as tmp:
            policy=telemetry.parse('fortis-telemetry-policy 1\nchannel '+tmp+'/channel\nkey k '+'00'*32+'\nfield S 1 a redact String\nfield S 1 b hash String\n')
            with patch.object(telemetry,'_mode',(telemetry.POLICY,policy)):
                permitted=telemetry.observe('S',1,'f','success',[('a','PRIVATE'),('b','PRIVATE'),('c','PRIVATE')],[],1,2)
            policy.channel.close()
            with open(tmp+'/channel', encoding='utf-8') as stream: canonical=json.load(stream)
            self.assertEqual(permitted,canonical['fields'])
            self.assertEqual(permitted['a'],'[redacted]')
            self.assertNotIn('PRIVATE',json.dumps(canonical))

    def test_random_ids_retry_zero(self):
        with patch.object(tracing.secrets,'token_hex',side_effect=['00'*8,'ab'*8]):
            self.assertEqual(tracing.random_id(8),'ab'*8)

    def test_failed_inflight_batch_is_counted_once_when_flush_times_out(self):
        config = tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'})
        entered, fail, counted, resume = (threading.Event() for _ in range(4))
        def sender(body, timeout):
            entered.set()
            fail.wait(2)
            raise OSError('collector unavailable')
        processor = tracing.Processor(config, sender=sender)
        original = processor.condition
        class PauseAfterFailure:
            def __getattr__(self, name): return getattr(original, name)
            def __enter__(self): return original.__enter__()
            def __exit__(self, *args):
                result = original.__exit__(*args)
                # Force the real scheduling gap between reporting a failed batch and clearing inflight.
                if threading.current_thread() is processor.thread and processor.dropped and not counted.is_set():
                    counted.set()
                    resume.wait(2)
                return result
        try:
            for _ in range(512): processor.submit({})
            self.assertTrue(entered.wait(1))
            processor.condition = PauseAfterFailure()
            fail.set()
            self.assertTrue(counted.wait(1))
            processor.flush(.001)
            self.assertEqual(processor.dropped, 512)
        finally:
            fail.set()
            resume.set()
            processor.flush(1)
        self.assertFalse(processor.thread.is_alive())

    def test_numeric_configuration_uses_ascii_decimal_syntax(self):
        env = {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1', 'OTEL_TRACES_SAMPLER':'traceidratio'}
        for key in ('OTEL_EXPORTER_OTLP_TIMEOUT', 'OTEL_TRACES_SAMPLER_ARG'):
            for value in ('1_0', '１', '١', ' 1', '1 ', '\t1', '1\n', '.5_0'):
                with self.subTest(key=key, value=value), self.assertRaisesRegex(tracing.BadTelemetry, '^runtime.bad_telemetry$'):
                    tracing.Config.read('App', {**env, key:value})
            for value in ('1', '+1', '1.', '.5', '5e-1', '+.5E+0'):
                with self.subTest(key=key, value=value):
                    config = tracing.Config.read('App', {**env, key:value})
                    self.assertEqual(config.timeout if key.endswith('TIMEOUT') else config.ratio, float(value)/(1000 if key.endswith('TIMEOUT') else 1))

    def test_exporter_timeout_fits_positive_signed_nanoseconds(self):
        env = {'OTEL_EXPORTER_OTLP_ENDPOINT':'http://localhost:1'}
        for value in ('1e30', '1e309', '1e-300', '1e-999', '0.0000009', '9223372036854.776'):
            with self.subTest(value=value), self.assertRaisesRegex(tracing.BadTelemetry, '^runtime.bad_telemetry$'):
                tracing.Config.read('App', {**env, 'OTEL_EXPORTER_OTLP_TIMEOUT':value})
        for value, nanos in (('0.000001',1), ('0.0000019',1), ('9e12',9_000_000_000_000_000_000)):
            with self.subTest(value=value):
                self.assertEqual(tracing.Config.read('App', {**env, 'OTEL_EXPORTER_OTLP_TIMEOUT':value}).timeout, nanos/1_000_000_000)


def review_case(test, data, expect):
    if data['kind'] == 'state':
        test.assertEqual(tracing.Context.parse('00-'+'ab'*16+'-'+'cd'*8+'-01', data['value']).state, expect)
    elif data['kind'] == 'partial':
        test.assertEqual(tracing.rejected_spans(data['value'],3),expect)
    else:
        test.assertEqual(tracing.Config.read('App', {'OTEL_EXPORTER_OTLP_ENDPOINT':data['value']}).endpoint, expect)

from support import table_tests
table_tests(TracingTests, 'telemetry/review.json', review_case)


class QualifiedActivation(unittest.TestCase):
    def test_methods_pass_distinct_declaration_names_without_changing_frames(self):
        from interpreter.eval import Interpreter
        source = 'observation Seen {}\nclass First {\n @observe(Seen)\n func visit(self) {}\n}\nclass Second {\n @observe(Seen)\n func visit(self) {}\n}\nfunc main() { First().visit()\n Second().visit() }\n'
        it = Interpreter(source, 'names.ft')
        with patch.object(tracing, 'start', return_value=None) as start, patch.object(it, 'emit') as emit:
            head, body = it.funcs['main']
            it.call(head, body, [], None, None)
        self.assertEqual([c.args[0] for c in start.call_args_list], ['main.First.visit', 'main.Second.visit'])
        self.assertEqual([c.args[0]['function'] for c in emit.call_args_list], ['visit', 'visit'])
