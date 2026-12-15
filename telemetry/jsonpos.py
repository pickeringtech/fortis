"""JSON with the line and column of every value, by JSON Pointer (RFC 6901): where the query check (telemetry/querycheck.py)
locates a dashboard's query in its file (X-1412). The value itself is `json.loads`'s; this reader only finds where
each value starts, and the column of a string is that of its first character after the quote."""
from __future__ import annotations

import json
from typing import Dict, Tuple

WS = " \t\n\r"


def pointer(parts) -> str:
    return "".join("/" + str(p).replace("~", "~0").replace("/", "~1") for p in parts)


def positions(text: str) -> Dict[str, Tuple[int, int]]:
    """JSON Pointer -> (line, column), both from 1, for a text `json.loads` accepts."""
    out: Dict[str, Tuple[int, int]] = {}
    line_starts = [0]
    for i, c in enumerate(text):
        if c == "\n":
            line_starts.append(i + 1)

    def where(i: int) -> Tuple[int, int]:
        lo, hi = 0, len(line_starts) - 1
        while lo < hi:
            mid = (lo + hi + 1) // 2
            if line_starts[mid] <= i:
                lo = mid
            else:
                hi = mid - 1
        return lo + 1, i - line_starts[lo] + 1

    decoder = json.JSONDecoder()

    def ws(i: int) -> int:
        while i < len(text) and text[i] in WS:
            i += 1
        return i

    def value(i: int, path: list) -> int:
        i = ws(i)
        c = text[i]
        out[pointer(path)] = where(i + 1) if c == '"' else where(i)
        if c == "{":
            i = ws(i + 1)
            if text[i] == "}":
                return i + 1
            while True:
                i = ws(i)
                key, i = decoder.raw_decode(text, i)
                i = ws(i)
                i = value(i + 1, path + [key])     # past the `:`
                i = ws(i)
                if text[i] == "}":
                    return i + 1
                i += 1                              # the `,`
        if c == "[":
            i = ws(i + 1)
            if text[i] == "]":
                return i + 1
            n = 0
            while True:
                i = value(i, path + [n])
                n += 1
                i = ws(i)
                if text[i] == "]":
                    return i + 1
                i += 1
        _, end = decoder.raw_decode(text, i)
        return end

    value(0, [])
    return out
