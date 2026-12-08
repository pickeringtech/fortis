"""X-1298: the one table of what a line, a blank and a character are, for every file the toolchain reads, and the one
rendering of a character in a message (tests/cases/syntax/characters.json, shared with
fortis-syntax/tests/characters.rs)."""
import unittest
from support import table_tests
import characters
import lexer


def check(test, data, expect):
    op, text = data['op'], data['text']
    if op == 'lines':
        got = characters.lines(text)
    elif op == 'trim':
        got = characters.trim(text)
    elif op == 'first_refused':
        found = characters.first_refused(text)
        got = None if found is None else [found[0], found[1], characters.render(found[2])]
    elif op == 'quote':
        got = characters.quote(text)
    elif op == 'visible':
        got = characters.visible(text)
    elif op == 'decode':
        try:
            characters.decode(bytes(data['bytes']))
            got = 'ok'
        except ValueError as error:
            got = str(error)
    elif op == 'lex':
        with test.assertRaises(lexer.LexError) as raised:
            lexer.lex(text)
        got = [raised.exception.message, raised.exception.found]
    else:
        raise AssertionError(f'unknown op {op}')
    test.assertEqual(got, expect)


class Characters(unittest.TestCase):
    pass


table_tests(Characters, 'syntax/characters.json', check)


class EveryFormatCharacter(unittest.TestCase):
    """D-2035: the table holds every character Unicode's database calls a format character (Cf), at Python's version."""
    def test_every_cf_character_is_invisible(self):
        import unicodedata
        missing = [hex(c) for c in range(0x110000) if unicodedata.category(chr(c)) == 'Cf' and not characters.invisible(chr(c))]
        self.assertEqual(missing, [])

    def test_ranges_are_ordered_and_apart(self):
        for (_, hi), (lo, _) in zip(characters.INVISIBLE, characters.INVISIBLE[1:]):
            self.assertLess(hi + 1, lo)

