"""Multipart form bodies (Platform 4.2, Uploads; X-1408): the shared tables drive interpreter/multipart.py as they drive
fortis-runtime's multipart.rs."""
import support
import unittest
from interpreter import multipart
from support import table_tests


def body_bytes(segments):
    return b"".join(bytes.fromhex(s["hex"]) if isinstance(s, dict) else s.encode("utf-8") for s in segments)


def parsed(inp):
    """("refused", why) or ("parts", the parts as the table writes them)."""
    ok, b = multipart.boundary([("Content-Type", inp["contentType"])])
    if ok != "ok":
        return {"refused": ok}
    parts = multipart.parse(body_bytes(inp["body"]), b)
    if parts is None:
        return {"refused": multipart.BAD}
    out = []
    for p in parts:
        if p.file_name is None:
            out.append({"name": p.name, "text": p.text})
            continue
        row = {"name": p.name, "fileName": p.file_name, "file": multipart.file_name(p.file_name), "mediaType": multipart.media_type(p.content_type)}
        try:
            row["content"] = p.data.decode("utf-8")
        except UnicodeDecodeError:
            row["hex"] = p.data.hex()
        if p.absent():
            row["absent"] = True
        out.append(row)
    return {"parts": out}


class Multipart(unittest.TestCase):
    def test_limit_text(self):
        for n, text in [(5242880, "5 MiB"), (1048576, "1 MiB"), (1024, "1 KiB"), (1536, "1536 bytes"), (3072, "3 KiB"), (1000, "1000 bytes"), (1, "1 byte"), (0, "0 bytes")]:
            self.assertEqual(multipart.limit_text(n), text)

    def test_encoded_body_parses_back(self):
        parts = [("title", None, "", "a\"b\r\nc".encode()), ("file", "x\".csv", "text/csv", b"--fortis-form-0\r\n")]
        kind, body = multipart.encode(parts)
        self.assertEqual(kind, "multipart/form-data; boundary=fortis-form-1")
        ok, b = multipart.boundary([("Content-Type", kind)])
        got = multipart.parse(body, b)
        self.assertEqual([(p.name, p.file_name, p.data) for p in got], [("title", None, b"a\"b\r\nc"), ("file", "x\".csv", b"--fortis-form-0\r\n")])


def check(self, inp, expected):
    got = parsed(inp)
    if "count" in expected:
        self.assertEqual(len(got["parts"]), expected["count"])
    else:
        self.assertEqual(got, expected)


table_tests(Multipart, "forms/multipart.json", check)


def check_signature(self, inp, expected):
    self.assertEqual(multipart.detected_type(bytes.fromhex(inp["hex"])), expected["type"])


table_tests(Multipart, "forms/signatures.json", check_signature)

def check_client(self, inp, expected):
    parts = [(p["name"], p.get("fileName"), p.get("mediaType", ""), p.get("content", p.get("text", "")).encode("utf-8")) for p in inp["parts"]]
    kind, body = multipart.encode(parts)
    self.assertEqual((kind, body), (expected["contentType"], expected["body"].encode("utf-8")))
    ok, b = multipart.boundary([("Content-Type", kind)])
    self.assertEqual([(p.name, p.file_name, p.data) for p in multipart.parse(body, b)], [(n, f, d) for n, f, _, d in parts])


class Client(unittest.TestCase):
    pass


table_tests(Client, "http/multipart_client.json", check_client)

if __name__ == "__main__":
    unittest.main()
