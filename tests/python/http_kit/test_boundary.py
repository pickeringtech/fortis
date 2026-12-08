"""Platform 4.2 (v0.3 R5; PLAT-08-04; X-945): the boundary's judgement of a request's head, on the shared table
tests/cases/http/heads.json, which compiler/crates/fortis-runtime/tests/boundary.rs reads too. A row's `bytes` are its
characters, each one byte (all below U+0100), and its `limits` lower the defaults. Two seeded properties: `read` is
monotone (a prefix of the bytes is undecided or decided as the whole is), and a host that asks it only when
`worth_reading` says so, after each chunk of a random split, reaches the same decision."""
import unittest

from support import forall, table_tests
from interpreter import boundary as b
from interpreter import dispatch as d


def jsonify(got):
    if got[0] == "more":
        return {"read": "more"}
    if got[0] == "head":
        h, n = got[1], got[2]
        return {"read": "head", "method": h.method, "target": h.target, "http10": h.http10,
                "headers": [[k, v] for k, v in h.headers], "length": h.length, "close": h.close,
                "expectContinue": h.expect_continue, "taken": n}
    r = got[1]
    return {"read": "refused", "status": r.status, "code": r.code, "method": r.method, "target": r.target,
            "headers": None if r.headers is None else [[k, v] for k, v in r.headers]}


def monotone(test, data: bytes, limits: b.Limits):
    whole = b.read(data, limits)
    for k in range(len(data)):
        part = b.read(data[:k], limits)
        test.assertTrue(part == b.MORE or jsonify(part) == jsonify(whole), f"the first {k} bytes of {data!r}")


def fed(data: bytes, cuts, limits: b.Limits):
    buf, unjudged, at = b"", 0, 0
    for cut in list(cuts) + [len(data)]:
        cut = min(max(cut, at), len(data))
        buf += data[at:cut]
        unjudged += cut - at
        at = cut
        if b.worth_reading(buf, unjudged, limits):
            unjudged = 0
            r = b.read(buf, limits)
            if r != b.MORE:
                return r
    return b.MORE


def check(test, data, expect):
    raw = data["bytes"].encode("latin-1")
    limits = b.Limits(**data.get("limits", {}))
    got = b.read(raw, limits)
    want = dict(expect)
    wire = want.pop("wire", None)
    test.assertEqual(jsonify(got), want)
    if wire is not None:
        test.assertEqual(b.wire(b.answer(got[1], "rid-1")).decode("ascii"), wire)
    monotone(test, raw, limits)


class Heads(unittest.TestCase):
    pass


table_tests(Heads, "http/heads.json", check)


def response_wire(test, data, expect):
    if data['method'] != 'GET':
        return  # HEAD suppression belongs to the host, which reads the same table.
    headers = [('Content-Type', 'application/json'), ('Connection', 'close')]
    if data['status'] in (204, 304):
        headers.append(('cOnTeNt-LeNgTh', '4'))
    raw = b.wire(d.Response(data['status'], headers, '"hi"'))
    head, body = raw.decode().split('\r\n\r\n', 1)
    lines = head.split('\r\n')
    headers = dict((k.lower(), v) for k, v in (line.split(': ', 1) for line in lines[1:]))
    test.assertEqual({'status': int(lines[0].split()[1]), 'headers': headers, 'body': body}, expect)


class ResponseWire(unittest.TestCase):
    def test_informational_statuses_have_no_representation(self):
        for status in (100, 101, 103, 199):
            raw = b.wire(d.Response(status, [('Content-Length', '4')], 'body'))
            self.assertNotIn(b'Content-Length', raw)
            self.assertEqual(raw.split(b'\r\n\r\n', 1)[1], b'')


table_tests(ResponseWire, 'http/bodyless.json', response_wire)

PIECES = ["GET", "POST", " ", "  ", "/", "/a", "?q=1", "#", "HTTP/1.1", "HTTP/1.0", "\r\n", "\n", "\r", "Host: t",
          "X-A:", " v ", "Content-Length: 3", "Transfer-Encoding: chunked", "\x01", "abcdefgh", "\r\n\r\n", ":", "\t"]
SMALL = b.Limits(line=20, fields=3, head=60, body=5)


def random_head(rng):
    text = ""
    if rng.randint(0, 3) > 0:
        text += rng.choice(["GET /a HTTP/1.1\r\n", "POST /b?x=1 HTTP/1.0\r\n", "GET / HTTP/1.1\r\n"])
    text += "".join(rng.choice(PIECES) for _ in range(rng.randint(0, 24)))
    if rng.randint(0, 1):
        text += "\r\n\r\n"
    data = text.encode("latin-1")
    return data, sorted(rng.randint(0, len(data)) for _ in range(rng.randint(0, 6)))


class Properties(unittest.TestCase):
    @forall(random_head, cases=300)
    def test_read_is_monotone_on_random_heads(self, value):
        monotone(self, value[0], SMALL)

    @forall(random_head, cases=300)
    def test_a_host_that_reads_when_worth_it_decides_as_the_whole_does(self, value):
        data, cuts = value
        self.assertEqual(jsonify(fed(data, cuts, SMALL)), jsonify(b.read(data, SMALL)))

    def test_empty_lines_are_counted_in_pairs(self):
        self.assertEqual(b.empty_lines(b"\r\n\r\nGET"), 4)
        self.assertEqual(b.empty_lines(b"\r\n\r"), 2)
        self.assertEqual(b.empty_lines(b"\n\r\n"), 0)


if __name__ == "__main__":
    unittest.main()
