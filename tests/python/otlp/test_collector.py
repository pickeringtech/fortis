"""The reference collector rejects leaks, broken links, and malformed OTLP JSON."""
import importlib.util
from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[3]
spec = importlib.util.spec_from_file_location('otlp_check', ROOT / 'conformance/tools/otlp_check.py')
otlp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(otlp)


def span(sid='2' * 16, parent='1' * 16):
    return {'traceId': 'a' * 32, 'spanId': sid, 'parentSpanId': parent, 'name': 'GET /work/{name}',
            'kind': 2, 'startTimeUnixNano': '100', 'endTimeUnixNano': '200', 'attributes': []}


class Collector(unittest.TestCase):
    def test_normalization_keeps_parent_links_and_drops_times(self):
        spans = [span(), span('3' * 16, '2' * 16)]
        normalized = otlp.normalize(spans)
        self.assertEqual(normalized[1]['parentSpanId'], normalized[0]['spanId'])
        self.assertNotIn('startTimeUnixNano', normalized[0])
        self.assertNotIn('endTimeUnixNano', normalized[0])

    def test_validation_rejects_zero_ids_and_numeric_times(self):
        bad = span()
        bad.update(spanId='0' * 16, startTimeUnixNano=100)
        problems = otlp.span_problems([bad])
        self.assertTrue(any('spanId' in p for p in problems))
        self.assertTrue(any('startTimeUnixNano' in p for p in problems))

    def test_privacy_checks_every_exported_byte(self):
        self.assertTrue(otlp.privacy_problems(b'{"anything":"OTLP_PRIVATE_SECRET"}'))
        self.assertEqual(otlp.privacy_problems(b'{"resourceSpans":[]}'), [])

    def test_normalization_preserves_attribute_values(self):
        item = span()
        item['attributes'] = [{'key': 'db.operation.name', 'value': {'stringValue': 'select'}}]
        self.assertEqual(otlp.normalize([item])[0]['attributes'], item['attributes'])

    def test_validation_rejects_parent_in_another_trace(self):
        parent, child = span(), span('3' * 16, '2' * 16)
        child['traceId'] = 'b' * 32
        self.assertIn('parent and child have different trace IDs', otlp.span_problems([parent, child]))

    def test_no_policy_forbids_observation_attributes(self):
        item = span()
        item.update(kind=1, attributes=[{'key': 'observation.hidden', 'value': {'stringValue': 'value'}}])
        self.assertTrue(otlp.span_problems([item]))
        self.assertEqual(otlp.span_problems([item], policy=True), [])

    def test_port_normalization_only_changes_known_listener_ports(self):
        item = span()
        item['attributes'] = [{'key': 'server.port', 'value': {'intValue': '4318'}}]
        self.assertEqual(otlp.normalize([item], (4318,))[0]['attributes'][0]['value'], {'intValue': 'LOOPBACK_PORT'})
        self.assertEqual(item['attributes'][0]['value'], {'intValue': '4318'})

    def test_receiver_extracts_spans_and_closes_with_a_deadline(self):
        receiver = otlp.Receiver()
        try:
            receiver.batches = [{'resourceSpans': [{'scopeSpans': [{'spans': [span()]}]}]}]
            self.assertEqual(receiver.spans(), [span()])
        finally:
            receiver.close()
        self.assertFalse(receiver.thread.is_alive())

    def test_raw_request_handles_http10_and_duplicate_headers(self):
        receiver = otlp.Receiver()
        try:
            status, body = otlp.raw_request(receiver.server.server_port, '/echo', '1.0',
                                            [('traceparent', 'one'), ('traceparent', 'two')])
            self.assertEqual((status, body), (200, '7'))
        finally:
            receiver.close()

    def test_names_mode_rejects_bare_names_and_accepts_qualified_declarations(self):
        from unittest.mock import Mock, patch
        import tempfile
        receiver = Mock()
        expected = ['trace.names.app.First.visit', 'trace.names.app.Second.visit', 'trace.names.other.visit']
        for names, valid in ((['visit'] * 3, False), (expected, True)):
            spans = [dict(span(sid=str(i + 1) * 16), kind=1, name=name) for i, name in enumerate(names)]
            for item in spans:
                item.pop('parentSpanId')
            receiver.spans.return_value = spans
            receiver.server.server_port = 1
            with tempfile.TemporaryDirectory() as root, patch.object(otlp, 'run_command', return_value=(0, 'driven')):
                row = otlp.judge('unit', 'names', [], receiver, root, Path(root) / 'log')
            self.assertEqual(not row['errors'], valid, row)

    def test_mail_mode_requires_a_child_span_a_root_span_and_the_refusal(self):
        """X-1419: a request's `mail send` is the request span's child, main's has no parent and is ERROR with
        `mail.rejected`; each names the relay, its recipients' count and its message ID, and nothing else."""
        def attrs(recipients, error=None):
            out = [{'key': 'server.address', 'value': {'stringValue': '127.0.0.1'}}, {'key': 'server.port', 'value': {'intValue': '2525'}},
                   {'key': 'fortis.mail.recipients', 'value': {'intValue': recipients}},
                   {'key': 'fortis.mail.message_id', 'value': {'stringValue': '0' * 31 + '1@shop.example'}}]
            return out + ([{'key': 'error.type', 'value': {'stringValue': error}}] if error else [])
        request = dict(span('2' * 16), name='GET /send')
        request.pop('parentSpanId')
        child = dict(span('3' * 16, '2' * 16), name='mail send', kind=3, attributes=attrs('2'), status={'code': 0})
        root = dict(span('4' * 16), traceId='b' * 32, name='mail send', kind=3, attributes=attrs('1', 'mail.rejected'), status={'code': 2})
        root.pop('parentSpanId')
        good = [request, child, root]
        self.assertEqual(otlp.mail_problems(good, 2525, 0, '2\nmail.rejected\ndriven\n') + otlp.span_problems(good), [])
        orphan = dict(child, parentSpanId='9' * 16)
        self.assertTrue(otlp.mail_problems([request, orphan, root], 2525, 0, 'mail.rejected driven'))
        unrefused = dict(root, attributes=attrs('1'), status={'code': 0})
        self.assertTrue(otlp.mail_problems([request, child, unrefused], 2525, 0, 'mail.rejected driven'))
        self.assertTrue(otlp.mail_problems(good, 2526, 0, 'mail.rejected driven'))
        self.assertTrue(otlp.mail_problems(good, 2525, 1, 'mail.rejected driven'))
        leaked = dict(child, attributes=attrs('2') + [{'key': 'fortis.mail.subject', 'value': {'stringValue': 'Hi'}}])
        self.assertTrue(otlp.span_problems([request, leaked, root]))
        # the backends compare equal whatever their ports, message IDs and order of export
        moved = [dict(root, attributes=[dict(a, value={'stringValue': 'f' * 32 + '@shop.example'}) if a['key'] == 'fortis.mail.message_id' else
                                        dict(a, value={'intValue': '4000'}) if a['key'] == 'server.port' else a for a in root['attributes']]), child, request]
        self.assertEqual(otlp.mail_normalized(moved), otlp.mail_normalized(good))

    def test_mail_relay_takes_a_message_and_refuses_a_recipient(self):
        import socket
        relay = otlp.Relay()
        try:
            with socket.create_connection(('127.0.0.1', relay.port), timeout=5) as sock:
                lines = sock.makefile('rb')
                said = [lines.readline()]
                for command in (b'EHLO x', b'MAIL FROM:<a@b.example>', b'RCPT TO:<refused@b.example>', b'RSET', b'MAIL FROM:<a@b.example>',
                                b'RCPT TO:<c@b.example>', b'DATA', b'Subject: x\r\n\r\n..dot\r\n.', b'QUIT'):
                    sock.sendall(command + b'\r\n')
                    said.append(lines.readline())
            self.assertEqual([line[:3] for line in said], [b'220', b'250', b'250', b'550', b'250', b'250', b'250', b'354', b'250', b'221'])
        finally:
            relay.close()
        self.assertFalse(relay.thread.is_alive())

    def test_command_creates_its_log_directory_in_a_clean_worktree(self):
        import os
        import sys
        import tempfile
        with tempfile.TemporaryDirectory() as root:
            log = Path(root) / 'fresh' / 'probe.log'
            code, output = otlp.run_command([sys.executable, '-c', 'print("probe ran")'], os.environ.copy(), log, 5)
            self.assertEqual((code, output), (0, 'probe ran\n'))
            self.assertEqual(log.read_text(encoding='utf-8'), output)

    def test_weave_judgement_requires_outer_status_parentage_fields_and_duration(self):
        from copy import deepcopy
        statuses = {'AfterFailure': 2, 'BeforeFailure': 2, 'BeforeMapped': 0, 'MappedBody': 0,
                    'NoAspects': 0, 'OuterMaps': 0, 'RefailingHandler': 2, 'SuccessfulHooks': 0, 'UnmappedBody': 2}
        counts = {'AfterFailure': 1, 'BeforeFailure': 1, 'BeforeMapped': 2, 'MappedBody': 1,
                  'NoAspects': 0, 'OuterMaps': 2, 'RefailingHandler': 1, 'SuccessfulHooks': 2, 'UnmappedBody': 1}
        spans = []
        for prefix in ('function', 'State.method'):
            for case, status in statuses.items():
                sid = str(len(spans))
                attrs = [] if case.startswith('Before') else [{'key': 'observation.value', 'value': {'stringValue': '42'}}]
                if status: attrs.append({'key': 'error.type', 'value': {'stringValue': 'failure'}})
                spans.append(dict(span(sid=sid), name=f'main.{prefix}{case}', kind=1,
                                  attributes=attrs, status={'code': status}))
                for _ in range(counts[case]):
                    spans.append(dict(span(sid=str(len(spans)), parent=sid), name='main.beforeProbe', kind=1))
        self.assertEqual(otlp.weave_problems(spans), [])
        for key, value in [('status', {'code': 0}), ('attributes', []), ('endTimeUnixNano', '150')]:
            bad = deepcopy(spans)
            bad[0][key] = value
            self.assertTrue(otlp.weave_problems(bad), key)
        bad = deepcopy(spans)
        bad[1].pop('parentSpanId')
        self.assertTrue(otlp.weave_problems(bad))
        self.assertTrue(otlp.weave_problems(spans[1:]))
