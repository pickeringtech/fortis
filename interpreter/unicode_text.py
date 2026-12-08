"""Unicode case mapping and normalisation (LR 6.6) from the Unicode 15.1 tables in unicode_data.py.

`upper` and `lower` are the full default case mappings: language independent, with SpecialCasing's unconditional
mappings, and Final_Sigma for `lower` as Unicode 15.1 defines it (Table 3-17). `nfc` and `nfd` are UAX #15's
canonical forms. Nothing here asks the host's Unicode database, so every Python gives the bytes that the VM and
native code give (fortis-runtime/src/case.rs and normalise.rs, the same algorithms over the same tables).
"""
from bisect import bisect_right
from interpreter import unicode_data as data

S_BASE, L_BASE, V_BASE, T_BASE = 0xAC00, 0x1100, 0x1161, 0x11A7
L_COUNT, V_COUNT, T_COUNT = 19, 21, 28
N_COUNT = V_COUNT * T_COUNT
S_COUNT = L_COUNT * N_COUNT
SIGMA, SMALL_SIGMA, FINAL_SIGMA = 'Σ', 'σ', 'ς'

_CLASS = {n: c for a, b, c in data.COMBINING_CLASS for n in range(a, b + 1)}


def _within(ranges, n):
    i = bisect_right(ranges, (n, 0x110000)) - 1
    return i >= 0 and ranges[i][0] <= n <= ranges[i][1]


# ---------------------------------------------------------------------------------------------- case mapping

def upper(text: str) -> str:
    """The full uppercase mapping of each scalar (`straße` becomes `STRASSE`)."""
    return text.translate(data.UPPERCASE)


def lower(text: str) -> str:
    """The full lowercase mapping of each scalar, with a capital sigma in the Final_Sigma context mapped to `ς`."""
    if SIGMA not in text:
        return text.translate(data.LOWERCASE)
    out = []
    for i, ch in enumerate(text):
        if ch == SIGMA:
            out.append(FINAL_SIGMA if final_sigma(text, i) else SMALL_SIGMA)
        else:
            out.append(data.LOWERCASE.get(ord(ch), ch))
    return ''.join(out)


def final_sigma(text: str, i: int) -> bool:
    """Table 3-17: before `i`, a cased scalar and then any case-ignorable ones; after it, not any case-ignorable
    scalars and then a cased one. A scalar that is both cased and case-ignorable counts as cased."""
    j = i - 1
    while True:
        if j < 0:
            return False
        n = ord(text[j])
        if _within(data.CASED, n):
            break
        if not _within(data.CASE_IGNORABLE, n):
            return False
        j -= 1
    for ch in text[i + 1:]:
        n = ord(ch)
        if _within(data.CASED, n):
            return False
        if not _within(data.CASE_IGNORABLE, n):
            return True
    return True


# ---------------------------------------------------------------------------------------------- normalisation

def nfd(text: str) -> str:
    """Canonical decomposition, then the canonical ordering of each run of combining marks."""
    if text.isascii():
        return text
    return ''.join(map(chr, _ordered(_decomposed(text))))


def nfc(text: str) -> str:
    """Canonical decomposition and ordering, then canonical composition."""
    if text.isascii():
        return text
    return ''.join(map(chr, _composed(_ordered(_decomposed(text)))))


def _decomposed(text):
    out = []
    for ch in text:
        n = ord(ch)
        s = n - S_BASE
        if 0 <= s < S_COUNT:
            out.append(L_BASE + s // N_COUNT)
            out.append(V_BASE + s % N_COUNT // T_COUNT)
            if s % T_COUNT:
                out.append(T_BASE + s % T_COUNT)
        else:
            d = data.DECOMPOSITION.get(n)
            if d is None:
                out.append(n)
            else:
                out.extend(map(ord, d))
    return out


def _ordered(points):
    """Each run of scalars whose combining class is not 0, stably sorted by class."""
    i, end = 0, len(points)
    while i < end:
        if not _CLASS.get(points[i]):
            i += 1
            continue
        j = i
        while j < end and _CLASS.get(points[j]):
            j += 1
        if j - i > 1:
            points[i:j] = sorted(points[i:j], key=_CLASS.__getitem__)
        i = j
    return points


def _pair(first, second):
    if L_BASE <= first < L_BASE + L_COUNT and V_BASE <= second < V_BASE + V_COUNT:
        return S_BASE + ((first - L_BASE) * V_COUNT + second - V_BASE) * T_COUNT
    s = first - S_BASE
    if 0 <= s < S_COUNT and s % T_COUNT == 0 and T_BASE < second < T_BASE + T_COUNT:
        return first + second - T_BASE
    return data.COMPOSITION.get((first, second))


def _composed(points):
    """UAX #15's canonical composition: each scalar joins the last starter when nothing between them blocks it
    (a scalar between of class 0, or of a class not below its own) and the pair has a primary composite."""
    out, starter, last = [], None, 0
    for n in points:
        c = _CLASS.get(n, 0)
        if starter is not None and (len(out) - 1 == starter or last < c):
            joined = _pair(out[starter], n)
            if joined is not None:
                out[starter] = joined
                continue
        if c == 0:
            starter = len(out)
        last = c
        out.append(n)
    return out
