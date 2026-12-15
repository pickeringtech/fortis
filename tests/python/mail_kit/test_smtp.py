"""X-1419: the mail kit's SMTP session, interpreter/smtp.py against the shared table tests/cases/mail/smtp.json and the
scripted server (scripted_smtp.py), which fortis-runtime's tests/smtp.rs runs too.

A row's `script` is the server's side of the session. The mailer is the input's: `security` (`StartTls`, `Tls` or
`Plain`), a `login` (user and password) when given, `hello` (`localhost` unless given), `timeoutMs` (60 s unless
given), whether it trusts the test authority (`trust`, true unless false), the `host` it names (the scripted server's
`127.0.0.1` unless given, then at `port`), and the `hosts` its `Network` was narrowed to; its `Network` is a test's,
which reaches loopback only. `connect` is `closed` for a port nothing listens on. The message is the input's
`message`, written already: the envelope's `sender` and `recipients`, and its `data`.

The expectation is the lines the server read (`sent`, a message after DATA as one entry, dot-stuffed and without its
final `.` line), and the `outcome` `sent`, or the failure's `code` and `payload` (`PORT` stands for the server's)."""
import socket
import unittest

from support import table_tests
from interpreter import mail, smtp
from mail_kit import scripted_smtp


def closed_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def run(data):
    script = data["script"]
    session = scripted_smtp.Session(script) if script else None
    port = session.port if session is not None else data.get("port", closed_port() if data.get("connect") == "closed" else 25)
    login = data.get("login")
    settings = mail.Settings(host=data.get("host", "127.0.0.1"), port=port, security=data["security"], user=login[0] if login else None,
                             password=login[1] if login else None, hello=data.get("hello", "localhost"), loopback=True,
                             hosts=mail_hosts(data.get("hosts")), timeout_ns=data.get("timeoutMs", 60000) * 1_000_000,
                             trust=(scripted_smtp.authority(),) if data.get("trust", True) else ())
    m = data["message"]
    written = mail.Written(sender=m["sender"], recipients=list(m["recipients"]), subject="", text="", html=None, attachments=[], data=m["data"])
    try:
        smtp.session(settings, written)
        outcome = {"outcome": "sent"}
    except mail.Refused as r:
        shown = str(port) if "port" not in data else None
        outcome = {"code": r.code, "payload": {k: (v.replace(shown, "PORT") if isinstance(v, str) and shown else v) for k, v in r.payload.items()}}
    sent = session.result()["sent"] if session is not None else []
    return dict({"sent": sent}, **outcome)


def mail_hosts(texts):
    from interpreter import egress
    return None if texts is None else egress.narrow(None, texts)


class Sessions(unittest.TestCase):
    def test_the_password_never_leaves_tls(self):
        """A login with `Plain` is refused when the mailer is made, so the session never meets one."""
        with self.assertRaises(mail.Refused):
            mail.create("127.0.0.1", 25, "Plain", "orders", "s3cret", "localhost", True, None)

    def test_a_send_is_one_span_and_one_series(self):
        """`send` through a server's mailer: one `CLIENT` span `mail send`, `ERROR` with the code when it fails, and the
        metric's outcome; a message that fails its checks is neither (Platform 6.6)."""
        from unittest import mock
        from interpreter import metrics, tracing

        class Span:
            def __init__(self, name, kind, attrs):
                self.name, self.kind, self.attrs, self.code = name, kind, dict(attrs), None

            def error(self, code):
                self.code = code
        spans = []

        def start(name, kind, attrs, incoming=None):
            spans.append(Span(name, kind, attrs))
            return spans[-1]
        ok = [l for r in __import__("support").read_cases("mail/smtp.json") if r["name"] == "plain_to_a_relay" for l in [r["input"]["script"]]][0]
        refused = ["send 554 5.3.2 no", "read"]
        draft = mail.Draft(sender=mail.Mailbox("orders@shop.example"), to=[mail.Mailbox("ada@example.com")], subject="Hi", text="Hi")
        metrics.REGISTRY.reset()
        try:
            with mock.patch.object(tracing, "start", start), mock.patch.object(tracing, "finish", lambda span, permitted=None: None):
                for script in (ok, refused):
                    session = scripted_smtp.Session(script)
                    s = mail.Settings(host="127.0.0.1", port=session.port, security="Plain", loopback=True)
                    try:
                        mail.send(s, draft, 0)
                    except mail.Refused:
                        pass
                    session.result()
                with self.assertRaises(mail.Refused):
                    mail.send(mail.Settings(host="127.0.0.1", port=1, security="Plain", loopback=True), mail.Draft(sender=draft.sender, to=[], subject="Hi", text="Hi"), 0)
            text = metrics.REGISTRY.exposition()
        finally:
            metrics.REGISTRY.reset()
        self.assertEqual([(sp.name, sp.kind, sp.code, sp.attrs["fortis.mail.recipients"], sp.attrs["server.address"]) for sp in spans],
                         [("mail send", 3, None, 1, "127.0.0.1"), ("mail send", 3, "mail.rejected", 1, "127.0.0.1")])
        self.assertRegex(spans[0].attrs["fortis.mail.message_id"], r"^[0-9a-f]{32}@shop\.example$")
        self.assertIn('mail_send_duration_seconds_count{server_address="127.0.0.1",outcome="sent"} 1\n', text)
        self.assertIn('mail_send_duration_seconds_count{server_address="127.0.0.1",outcome="rejected"} 1\n', text)
        self.assertEqual(text.count("mail_send_duration_seconds_count"), 2)

    def test_dot_stuffing(self):
        self.assertEqual(smtp.dot_stuffed("a\r\n.b\r\n..\r\n"), b"a\r\n..b\r\n...\r\n.\r\n")


table_tests(Sessions, "mail/smtp.json", lambda test, data, expect: test.assertEqual(run(data), expect))
