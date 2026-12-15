"""X-1419: the mail kit's addresses, the checks a message passes and how it is written, interpreter/mail.py against the
shared tables tests/cases/mail/address.json and write.json, which fortis-runtime's tests/mail.rs reads too.

An address row's `text` is parsed: the expectation is whether it is an address. A writing row's `message` holds the
fields of a `Message` (an address and an optional `name` for each mailbox; a file's `content` as text or `bytes` as
integers; `headers` as name and value pairs), written at `date` (seconds since the epoch) as the outbox's message
`number`: the expectation is the envelope's `recipients` and the message's `data`, or the failure's `code` and
`field`."""
import unittest

from support import table_tests
from interpreter import mail


def mailbox(b):
    return mail.Mailbox(address=b["address"], name=b.get("name"))


def draft(m):
    files = [mail.File(name=f["name"], content_type=f["contentType"], content=bytes(f["bytes"]) if "bytes" in f else f["content"].encode("utf-8"))
             for f in m.get("attachments", [])]
    return mail.Draft(sender=mailbox(m["sender"]), to=[mailbox(b) for b in m["to"]], cc=[mailbox(b) for b in m.get("cc", [])],
                      bcc=[mailbox(b) for b in m.get("bcc", [])], reply_to=mailbox(m["replyTo"]) if "replyTo" in m else None,
                      subject=m["subject"], text=m["text"], html=m.get("html"), attachments=files,
                      headers=[(n, v) for n, v in m.get("headers", [])])


def written(data):
    m = data["message"]
    try:
        w = mail.write(draft(m), mail.date(data["date"]), mail.message_id(data["number"], m["sender"]["address"]))
    except mail.Refused as r:
        return {"code": r.code, "field": r.payload["field"]}
    return {"recipients": w.recipients, "data": w.data}


def parsed(text):
    try:
        return mail.parse_address(text) == text
    except mail.Refused as r:
        assert r.code == mail.BAD_ADDRESS and r.payload == {}, r.payload       # the text is personal data: never kept
        return False


class Addresses(unittest.TestCase):
    pass


class Writing(unittest.TestCase):
    def test_no_written_line_is_longer_than_998(self):
        from support import read_cases
        for row in read_cases("mail/write.json"):
            for line in row["expect"].get("data", "").split("\r\n"):
                self.assertLessEqual(len(line), 998, row["name"])

    def test_every_line_ends_with_cr_lf(self):
        from support import read_cases
        for row in read_cases("mail/write.json"):
            data = row["expect"].get("data")
            if data is not None:
                self.assertTrue(data.endswith("\r\n"), row["name"])
                self.assertNotIn("\n", data.replace("\r\n", ""), row["name"])
                self.assertNotIn("\r", data.replace("\r\n", ""), row["name"])

    def test_the_message_is_ascii(self):
        from support import read_cases
        for row in read_cases("mail/write.json"):
            self.assertTrue(row["expect"].get("data", "").isascii(), row["name"])

    def test_an_independent_reader_reads_every_message_back_to_its_fields(self):
        """Python's email package, which shares no code with the writer, reads each written message of the table back:
        the sender, the recipients' addresses and names as given, the subject, the program's headers, the text (each line with its
        line end, D-2901), the HTML fragment and every file's name, type and bytes; no Bcc header, and no defect."""
        import email
        import email.header
        import email.policy
        import email.utils
        import re
        from support import read_cases

        def lines(text):
            t = text.replace("\r\n", "\n").replace("\r", "\n")
            return t if t.endswith("\n") else t + "\n"

        def mailboxes(msg, header):
            """The header's mailboxes as (address, name), each name exactly as it decodes. RFC 2047 §6.2 says white
            space between adjacent encoded-words is not displayed, so a long name the writer splits into encoded-words
            on folded lines reads back whole. CPython's address parser (the header's `addresses`) keeps a space there
            before Python 3.14 (its get_phrase joins adjacent encoded-words only from 3.14), and on every version makes
            each run of spaces inside an encoded-word one space. So the name comes from the raw header:
            email.utils.getaddresses splits it into mailboxes, and email.header.decode_header, which drops the white
            space between adjacent encoded-words on every version, decodes each name."""
            raw = [value for name, value in msg.raw_items() if name.lower() == header.lower()]
            self.assertLessEqual(len(raw), 1, header)
            if not raw:
                return []
            unfolded = re.sub(r"\r\n(?=[ \t])", "", raw[0])        # RFC 5322 §2.2.3: unfolding removes each CRLF
            return [(address, str(email.header.make_header(email.header.decode_header(name))))
                    for name, address in email.utils.getaddresses([unfolded])]
        for row in read_cases("mail/write.json"):
            data = row["expect"].get("data")
            if data is None:
                continue
            m = row["input"]["message"]
            with self.subTest(row=row["name"]):
                msg = email.message_from_bytes(data.encode("ascii"), policy=email.policy.default)
                self.assertEqual(msg.defects, [])
                for header, boxes in (("From", [m["sender"]]), ("To", m["to"]), ("Cc", m.get("cc", [])), ("Reply-To", [m["replyTo"]] if "replyTo" in m else [])):
                    # each name as given, every space kept; a blank name is no name
                    want = [(b["address"], b["name"] if (b.get("name") or "").strip() else "") for b in boxes]
                    self.assertEqual(mailboxes(msg, header), want, header)
                    # the address parser agrees on the addresses
                    got = [a.addr_spec for a in msg[header].addresses] if msg[header] is not None else []
                    self.assertEqual(got, [b["address"] for b in boxes], header)
                self.assertIsNone(msg["Bcc"])
                self.assertEqual(msg["Subject"], m["subject"])
                for name, value in m.get("headers", []):
                    self.assertEqual(msg[name], value)
                self.assertEqual(lines(msg.get_body(("plain",)).get_content()), lines(m["text"]))
                if "html" in m:
                    self.assertIn(m["html"].replace("\r\n", "\n"), lines(msg.get_body(("html",)).get_content()))
                files = list(msg.iter_attachments()) if msg.is_multipart() else []
                self.assertEqual([(f.get_filename(), f.get_content_type(), f.get_payload(decode=True)) for f in files],
                                 [(f["name"], f["contentType"], bytes(f["bytes"]) if "bytes" in f else f["content"].encode("utf-8"))
                                  for f in m.get("attachments", [])])

    def test_a_server_mailers_ids_are_random(self):
        a, b = mail.message_id(None, "orders@shop.example"), mail.message_id(None, "orders@shop.example")
        self.assertNotEqual(a, b)
        self.assertRegex(a, r"^[0-9a-f]{32}@shop\.example$")

    def test_an_outbox_counts_only_what_it_keeps(self):
        box = mail.Outbox()
        s = mail.Settings(outbox=box)
        good = draft({"sender": {"address": "orders@shop.example"}, "to": [{"address": "ada@example.com"}], "subject": "Hi", "text": "Hi"})
        bad = draft({"sender": {"address": "orders@shop.example"}, "to": [], "subject": "Hi", "text": "Hi"})
        mail.send(s, good, 0)
        with self.assertRaises(mail.Refused):
            mail.send(s, bad, 0)
        mail.send(s, good, 0)
        self.assertEqual([w.data.split("Message-ID: <")[1][:32] for w in box.sent], [f"{1:032x}", f"{2:032x}"])

    def test_a_message_past_the_limit_is_not_kept(self):
        box = mail.Outbox()
        s = mail.Settings(outbox=box, max_size=1024)
        big = draft({"sender": {"address": "orders@shop.example"}, "to": [{"address": "ada@example.com"}], "subject": "Hi", "text": "x" * 2000})
        with self.assertRaises(mail.Refused) as caught:
            mail.send(s, big, 0)
        self.assertEqual((caught.exception.code, caught.exception.payload), ("mail.too_large", {"limit": 1024}))
        self.assertEqual((box.sent, box.count), ([], 0))


class Settings(unittest.TestCase):
    def test_a_login_never_goes_with_plain(self):
        with self.assertRaises(mail.Refused) as caught:
            mail.create("127.0.0.1", 25, "Plain", "user", "secret", "localhost", True, None)
        self.assertEqual(caught.exception.payload, {"field": "login"})

    def test_a_host_that_is_no_host(self):
        for host in ("", "smtp.example.com:587", "smtp://example.com", "a b"):
            with self.assertRaises(mail.Refused) as caught:
                mail.create(host, 587, "StartTls", None, None, "localhost", False, None)
            self.assertEqual(caught.exception.payload, {"field": "host"}, host)

    def test_hello_names(self):
        for name in ("localhost", "mail.example.com", "[192.0.2.1]", "[IPv6:2001:db8::1]"):
            mail.create("smtp.example.com", 587, "StartTls", None, None, name, False, None)
        for name in ("", "a b", "[192.0.2]", "[2001:db8::1]", "-bad.example"):
            with self.assertRaises(mail.Refused) as caught:
                mail.create("smtp.example.com", 587, "StartTls", None, None, name, False, None)
            self.assertEqual(caught.exception.payload, {"field": "hello"}, name)


def made(data):
    """tests/cases/mail/settings.json's row: `Mailer.create`'s settings made, or the field it refuses; fortis-runtime's
    tests/mail.rs runs the same rows."""
    try:
        mail.create(data["host"], 587, data["security"], data.get("user"), data.get("password"), data["hello"], False, None)
        return {"ok": True}
    except mail.Refused as r:
        return {"field": r.payload["field"]}


table_tests(Settings, "mail/settings.json", lambda test, data, expect: test.assertEqual(made(data), expect))
table_tests(Addresses, "mail/address.json", lambda test, data, expect: test.assertEqual(parsed(data["text"]), expect, data["text"]))
table_tests(Writing, "mail/write.json", lambda test, data, expect: test.assertEqual(written(data), expect))
