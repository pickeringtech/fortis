"""The `sqlite` binding's front end: one SQL statement checked against the visible models (LR 16.3; X-993, X-1406).

The core here is pure: it takes the block's text segments, a type descriptor per hole, the visible tables and the
expected type, and returns the statement the database runs (the block's text with each hole replaced by a
placeholder, after a `/*fortis.data …*/` header) or the first finding, at a scalar offset in the text with one
slot per hole. The Rust peer is fortis-types::sql; `tests/cases/data/blocks.json` holds both to the same records and
statements. Everything that is SQLite's own sits in one row of DIALECTS (LR 16.3 "Dialects"), so a second dialect is
a second row: the passes, the hole and row rules, the findings and the header are shared.
"""
from __future__ import annotations

from dataclasses import dataclass, field
import json
import re
from typing import Optional

INTEGERS = {'Int': (-(1 << 63), (1 << 63) - 1), 'Int64': (-(1 << 63), (1 << 63) - 1),
            'Int32': (-(1 << 31), (1 << 31) - 1), 'Int16': (-(1 << 15), (1 << 15) - 1), 'Int8': (-128, 127),
            'UInt64': (0, (1 << 64) - 1), 'UInt32': (0, (1 << 32) - 1), 'UInt16': (0, 65535), 'UInt8': (0, 255)}
ALIASES = {'Int64': 'Int', 'UInt': 'UInt64', 'Byte': 'UInt8'}
CONTEXT = 'sqlite block'
RAW_HINT = 'write it as a raw block (`RawQuery[R]` or `RawChange`), which runs with `RawSql`'


@dataclass(frozen=True)
class Dialect:
    tag: str
    module: str
    functions: frozenset
    division_nullable: bool          # SQLite gives NULL for a zero divisor; PostgreSQL raises an error
    numeric_sums: bool               # SUM of an integer and AVG give PostgreSQL's numeric, which no column type holds
    raw_refused: frozenset           # first keywords a raw block may not start with

    def placeholder(self, index: int) -> str:
        return '?' if self.tag == 'sqlite' else '$' + str(index + 1)


AGGREGATES = frozenset({'COUNT', 'SUM', 'TOTAL', 'AVG', 'MIN', 'MAX'})
DIALECTS = {
    'sqlite': Dialect('sqlite', 'fortis.data.sqlite',
                      frozenset({'COUNT', 'SUM', 'TOTAL', 'AVG', 'MIN', 'MAX', 'COALESCE', 'LOWER', 'UPPER', 'TRIM', 'LENGTH', 'ABS'}),
                      True, False,
                      frozenset({'PRAGMA', 'ATTACH', 'DETACH', 'VACUUM', 'BEGIN', 'COMMIT', 'END', 'ROLLBACK', 'SAVEPOINT', 'RELEASE'})),
    # The PostgreSQL row (design-blocks B.4, design-data 1.7): installed by fortis.data.postgres when its adapter
    # ships; until then no module installs it, so a `postgres` block is E-EMB-001 in a program.
    'postgres': Dialect('postgres', 'fortis.data.postgres',
                        frozenset({'COUNT', 'SUM', 'AVG', 'MIN', 'MAX', 'COALESCE', 'LOWER', 'UPPER', 'TRIM', 'LENGTH', 'ABS'}),
                        False, True,
                        frozenset({'BEGIN', 'COMMIT', 'END', 'ROLLBACK', 'SAVEPOINT', 'RELEASE', 'START', 'SET', 'RESET',
                                   'LISTEN', 'UNLISTEN', 'NOTIFY', 'COPY', 'PREPARE', 'DEALLOCATE', 'DISCARD', 'LOCK', 'VACUUM'})),
}
# The tags a block may carry; `sql` stays free for a later portable form (the owner's decision of 9 December).
RESERVED_TAGS = {'sql'}


class Finding(Exception):
    def __init__(self, code: str, message: str, offset: Optional[int], fields: Optional[dict] = None, status: str = ''):
        super().__init__(message)
        self.code, self.message, self.offset, self.fields, self.status = code, message, offset, fields or {}, status

    def as_dict(self):
        return {'code': self.code, 'message': self.message, 'offset': self.offset, 'fields': self.fields}


# ---- types ----------------------------------------------------------------------------------------------------

@dataclass(frozen=True)
class SqlType:
    """A column, hole or expression type. `ident` is its identity: a builtin's name, or a newtype's or enum's."""
    ident: str
    base: str = ''                    # Int, Float, Bool, String; '' for an unsupported type
    kind: str = 'plain'               # plain, nominal, enum, password, unsupported
    lo: Optional[int] = None          # refinement bounds: the value of an integer, the scalar count of a String
    hi: Optional[int] = None
    variants: tuple = ()
    key: str = ''                     # a newtype's or enum's declaration, when the checker knows it

    @property
    def identity(self) -> str:
        return self.key or self.ident

    def show(self) -> str:
        if self.kind != 'plain' or (self.lo is None and self.hi is None):
            return self.ident
        bounds = ('' if self.lo is None else str(self.lo)) + '..' + ('' if self.hi is None else str(self.hi))
        return self.ident + ('<scalars: ' + bounds + '>' if self.base == 'String' else '<' + bounds + '>')

    @property
    def family(self) -> str:
        return {'Int': 'integer', 'Float': 'number', 'Bool': 'Bool', 'String': 'text'}.get(self.base, '')

    def bounds(self):
        """The interval a value of this type lies in: its refinement within its representation's range."""
        natural = INTEGERS.get(self.ident, (None, None)) if self.kind == 'plain' else (None, None)
        if self.base == 'String':
            natural = (0, None)
        lo = self.lo if self.lo is not None else natural[0]
        hi = self.hi if self.hi is not None else natural[1]
        return lo, hi

    def plain(self) -> 'SqlType':
        """Refinements and newtypes dropped, as arithmetic does (LR 16.3)."""
        return SqlType('Int' if self.base == 'Int' else self.base, self.base)


def INT(lo=None, hi=None):
    return SqlType('Int', 'Int', lo=lo, hi=hi)


FLOAT, BOOL, STRING = SqlType('Float', 'Float'), SqlType('Bool', 'Bool'), SqlType('String', 'String')
COUNT_TYPE = INT(0)


def parse_type(text: str, named: Optional[dict] = None):
    """A type spelling, with the named types a table or test declares, to (SqlType, optional)."""
    text = text.strip()
    optional = text.endswith('?')
    if optional:
        text = text[:-1].strip()
        if text.endswith('?'):
            return SqlType(text, kind='unsupported'), True
    named = named or {}
    if text in named:
        d = named[text]
        kind = d.get('kind', 'nominal')
        if kind == 'enum':
            return SqlType(text, 'String', 'enum', variants=tuple(d['variants'])), optional
        if kind == 'password':
            return SqlType(text, 'String', 'password'), optional
        if kind == 'unsupported':
            return SqlType(text, kind='unsupported'), optional
        inner, inner_optional = parse_type(d['type'], named)
        if inner_optional or inner.kind not in ('plain', 'nominal'):
            return SqlType(text, kind='unsupported'), optional
        lo, hi = inner.bounds() if inner.base == 'Int' else (inner.lo, inner.hi)
        return SqlType(text, inner.base, 'nominal', lo, hi), optional
    m = re.fullmatch(r'([A-Za-z][A-Za-z0-9]*)\s*<\s*(scalars:)?\s*(-?\d+)?\s*\.\.(<)?\s*(-?\d+)?\s*>', text)
    name = ALIASES.get(m[1] if m else text, m[1] if m else text)
    if name == 'StringView':
        name = 'StringView'
    if name in INTEGERS or name in ('Float', 'Bool', 'String', 'StringView'):
        base = 'Int' if name in INTEGERS else ('String' if name == 'StringView' else name)
        key = 'String' if name == 'StringView' else ''      # a view binds and compares as the String it shows
        if not m:
            return SqlType(name, base, key=key), optional
        if (m[2] is not None) != (base == 'String') or base not in ('Int', 'String'):
            return SqlType(text, kind='unsupported'), optional
        lo = int(m[3]) if m[3] is not None else None
        hi = int(m[5]) if m[5] is not None else None
        if m[4] and hi is not None:
            hi -= 1
        return SqlType(name, base, lo=lo, hi=hi), optional
    return SqlType(text, kind='unsupported'), optional


def admitted(t: SqlType) -> bool:
    return t.kind in ('plain', 'nominal', 'enum') and t.base in ('Int', 'Float', 'Bool', 'String')


def hint(t: SqlType, nullable: bool) -> str:
    return t.base + ('?' if nullable else '')


def show(t: SqlType, nullable: bool) -> str:
    return t.show() + ('?' if nullable else '')


def within(inner, outer) -> bool:
    (a, b), (c, d) = inner, outer
    return (c is None or (a is not None and a >= c)) and (d is None or (b is not None and b <= d))


def disjoint(inner, outer) -> bool:
    (a, b), (c, d) = inner, outer
    return (b is not None and c is not None and b < c) or (a is not None and d is not None and a > d)


def interval(bounds) -> str:
    lo, hi = bounds
    return '?' if lo is None and hi is None else '[' + ('?' if lo is None else str(lo)) + ', ' + ('?' if hi is None else str(hi)) + ']'


# ---- schema and rows ------------------------------------------------------------------------------------------

def storage_name(name: str) -> str:
    return ''.join(('_' if i and 'A' <= c <= 'Z' else '') + c.lower() if c.isascii() else c for i, c in enumerate(name))


@dataclass
class Column:
    name: str                          # the model's field
    type: SqlType
    nullable: bool = False
    key: bool = False
    generated: bool = False
    default: bool = False

    @property
    def storage(self):
        return storage_name(self.name)


@dataclass
class Table:
    name: str                          # the model's `table:`
    model: str
    columns: list


@dataclass
class Field:
    name: str
    type: SqlType
    nullable: bool = False
    init: bool = False


@dataclass
class Row:
    kind: str                          # model, class, scalar, other
    name: str
    fields: list = field(default_factory=list)
    type: Optional[SqlType] = None     # a scalar row's type
    nullable: bool = False


@dataclass
class Expected:
    kind: str                          # none, query, change, returning, rawquery, rawchange, other
    show: str = ''
    row: Optional[Row] = None


def table_from_json(d, named):
    columns = []
    for c in d['columns']:
        t, optional = parse_type(c['type'], named)
        columns.append(Column(c['name'], t, optional, c.get('key', False), c.get('generated', False), c.get('default', False)))
    return Table(d['table'], d['model'], columns)


def row_from_json(d, named, tables):
    if d is None:
        return None
    kind = d['kind']
    if kind == 'model':
        table = next(t for t in tables if t.model == d['name'])
        return Row('model', d['name'], [Field(c.name, c.type, c.nullable, c.default) for c in table.columns])
    if kind == 'class':
        fields = []
        for f in d['fields']:
            t, optional = parse_type(f['type'], named)
            fields.append(Field(f['name'], t, optional, f.get('init', False)))
        return Row('class', d['name'], fields)
    if kind == 'scalar':
        t, optional = parse_type(d['type'], named)
        return Row('scalar', t.show() + ('?' if optional else ''), type=t, nullable=optional)
    return Row('other', d['name'])


def expected_from_json(d, named, tables):
    if d is None:
        return Expected('none')
    return Expected(d['kind'], d.get('show', ''), row_from_json(d.get('row'), named, tables))


# ---- lexer ----------------------------------------------------------------------------------------------------

@dataclass
class Tok:
    kind: str                          # word, qname, bqname, str, int, real, hole, param, op, blob, eof
    text: str
    start: int
    end: int
    value: object = None

    @property
    def upper(self):
        return self.text.upper() if self.kind == 'word' else None


OPERATORS = ['->>', '||', '<=', '>=', '<>', '!=', '==', '<<', '>>', '->', '::', '=', '<', '>', '+', '-', '*', '/', '%',
             '&', '|', '~', '(', ')', ',', '.', ';']
WORD = re.compile(r'[A-Za-z_][A-Za-z0-9_$]*')
NUMBER = re.compile(r'0[xX][0-9A-Fa-f]+|(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?', re.ASCII)


def slot_text(segments):
    """The block's text with one U+FFFF per hole, and the offsets those slots stand at."""
    parts, slots, at = [], {}, 0
    for i, seg in enumerate(segments):
        parts.append(seg)
        at += len(seg)
        if i < len(segments) - 1:
            slots[at] = i
            parts.append('￿')
            at += 1
    return ''.join(parts), slots


def word_char(c: str) -> bool:
    return c.isascii() and (c.isalnum() or c == '_')


def lex(text: str, slots: dict) -> list:
    toks, i, n = [], 0, len(text)

    def inside(start, end, what):
        for j in range(start, end):
            if j in slots:
                raise Finding('E-EMB-003', 'a hole cannot stand inside ' + what, j, {})

    while i < n:
        c = text[i]
        if i in slots:
            if i > 0 and (word_char(text[i - 1]) or text[i - 1] == '$') and i - 1 not in slots:
                raise Finding('E-EMB-003', 'a hole cannot form part of a name or a number', i, {})
            if i + 1 < n and word_char(text[i + 1]) and i + 1 not in slots:
                raise Finding('E-EMB-003', 'a hole cannot form part of a name or a number', i, {})
            toks.append(Tok('hole', '${…}', i, i + 1, slots[i]))
            i += 1
        elif c in ' \t\r\n\f':
            i += 1
        elif text.startswith('--', i):
            end = text.find('\n', i)
            end = n if end < 0 else end
            inside(i, end, 'a comment')
            i = end
        elif text.startswith('/*', i):
            end = text.find('*/', i + 2)
            if end < 0:
                inside(i, n, 'a comment')
                raise Finding('E-EMB-002', 'a comment is not closed', i, {'construct': 'comment'})
            inside(i, end + 2, 'a comment')
            i = end + 2
        elif c in '\'"`[':
            close = {'\'': '\'', '"': '"', '`': '`', '[': ']'}[c]
            j, value = i + 1, []
            while True:
                if j >= n:
                    what = {'\'': 'a string literal', '"': 'a quoted name'}.get(c, 'a quoted name')
                    inside(i, n, what)
                    raise Finding('E-EMB-002', what[2:] + ' is not closed' if what.startswith('a ') else what, i,
                                  {'construct': 'string' if c == '\'' else 'name'})
                if text[j] == close:
                    if close != ']' and j + 1 < n and text[j + 1] == close:
                        value.append(close)
                        j += 2
                        continue
                    break
                value.append(text[j])
                j += 1
            inside(i, j + 1, 'a string literal' if c == '\'' else 'a quoted name')
            kind = {'\'': 'str', '"': 'qname'}.get(c, 'bqname')
            toks.append(Tok(kind, text[i:j + 1], i, j + 1, ''.join(value)))
            i = j + 1
        elif c in 'xX' and i + 1 < n and text[i + 1] == '\'':
            j = text.find('\'', i + 2)
            j = n - 1 if j < 0 else j
            inside(i, j + 1, 'a string literal')
            toks.append(Tok('blob', text[i:j + 1], i, j + 1))
            i = j + 1
        elif c in '0123456789' or (c == '.' and i + 1 < n and text[i + 1] in '0123456789'):
            m = NUMBER.match(text, i)
            end = m.end()
            if end < n and word_char(text[end]) and end not in slots:
                raise Finding('E-EMB-002', 'a malformed number', i, {'construct': 'number'})
            word = m.group()
            value = int(word, 16) if word[:2].lower() == '0x' else (int(word) if re.fullmatch(r'\d+', word) else None)
            if value is not None and value < (1 << 63):
                toks.append(Tok('int', word, i, end, value))
            else:
                # SQLite reads an integer past Int64 as a real (a hexadecimal one is refused when run)
                toks.append(Tok('real', word, i, end, float(value) if value is not None else float(word)))
            i = end
        elif WORD.match(text, i):
            m = WORD.match(text, i)
            toks.append(Tok('word', m.group(), i, m.end()))
            i = m.end()
        elif c == '?' or (c in ':@$' and i + 1 < n and (text[i + 1].isascii() and text[i + 1].isalpha() or text[i + 1] == '_')):
            j = i + 1
            while j < n and (word_char(text[j]) or text[j] == '$'):
                j += 1
            toks.append(Tok('param', text[i:j], i, j))
            i = j
        else:
            op = next((o for o in OPERATORS if text.startswith(o, i)), None)
            if op is None:
                raise Finding('E-EMB-002', 'an unexpected character `' + c + '`', i, {'construct': c})
            toks.append(Tok('op', op, i, i + len(op)))
            i += len(op)
    toks.append(Tok('eof', '', n, n))
    return toks


# ---- syntax tree ----------------------------------------------------------------------------------------------

@dataclass
class Node:
    kind: str                          # lit, null, bool, hole, col, unary, binary, like, in, between, is, case, cast, call, star
    at: int
    end: int = 0
    args: list = field(default_factory=list)
    op: str = ''
    value: object = None
    name: str = ''                     # column name, function name
    qualifier: str = ''
    quoted: bool = False
    negated: bool = False
    distinct: bool = False
    # filled by resolution and typing
    column: Optional[Column] = None
    source: object = None              # the scope entry a column comes from
    alias_of: object = None            # a result column an ORDER BY name stands for


@dataclass
class ResultColumn:
    at: int
    expr: Optional[Node] = None
    star: bool = False
    qualifier: str = ''
    alias: str = ''
    alias_at: int = 0
    typed: object = None


@dataclass
class TableRef:
    name: str
    at: int
    alias: str = ''
    join: str = ''                     # '', inner, left
    on: Optional[Node] = None
    table: Optional[Table] = None


@dataclass
class Statement:
    kind: str                          # select, insert, update, delete
    at: int
    columns: list = field(default_factory=list)      # result columns or RETURNING
    tables: list = field(default_factory=list)       # FROM and JOINs, or the target
    distinct: bool = False
    where: Optional[Node] = None
    group: list = field(default_factory=list)
    having: Optional[Node] = None
    order: list = field(default_factory=list)        # (Node, at)
    limit: Optional[Node] = None
    offset: Optional[Node] = None
    targets: list = field(default_factory=list)      # INSERT column names (name, at) or SET (name, at, Node)
    rows: list = field(default_factory=list)         # INSERT VALUES rows: list of Node lists
    returning: bool = False


STATEMENT_WORDS = {'SELECT', 'INSERT', 'UPDATE', 'DELETE'}
CLAUSE_WORDS = {'FROM', 'WHERE', 'GROUP', 'HAVING', 'ORDER', 'LIMIT', 'OFFSET', 'JOIN', 'INNER', 'LEFT', 'ON', 'AS',
                'SET', 'VALUES', 'RETURNING', 'AND', 'OR', 'NOT', 'IS', 'IN', 'LIKE', 'BETWEEN', 'CASE', 'WHEN',
                'THEN', 'ELSE', 'END', 'NULL', 'TRUE', 'FALSE', 'CAST', 'DISTINCT', 'ASC', 'DESC', 'NULLS', 'INTO',
                'SELECT', 'INSERT', 'UPDATE', 'DELETE', 'BY', 'OUTER', 'FIRST', 'LAST'}
OTHER_WORDS = {'UNION': '`UNION`', 'INTERSECT': '`INTERSECT`', 'EXCEPT': '`EXCEPT`', 'GLOB': '`GLOB`',
               'REGEXP': '`REGEXP`', 'MATCH': '`MATCH`', 'ESCAPE': '`ESCAPE`', 'COLLATE': '`COLLATE`',
               'ISNULL': '`ISNULL`', 'NOTNULL': '`NOTNULL`', 'EXISTS': '`EXISTS`', 'WINDOW': 'a window function',
               'OVER': 'a window function', 'FILTER': '`FILTER`', 'USING': 'another join form',
               'NATURAL': 'another join form', 'CROSS': 'another join form', 'RIGHT': 'another join form',
               'FULL': 'another join form', 'INDEXED': '`INDEXED BY`', 'RAISE': '`RAISE`', 'ILIKE': '`ILIKE`'}
CONSTANT_WORDS = {'CURRENT_TIME', 'CURRENT_DATE', 'CURRENT_TIMESTAMP'}


def semicolon(t: Tok):
    raise Finding('E-EMB-002', 'a block holds one statement, with no `;`', t.start, {'construct': ';'})


def refused_first_word(t: Tok, dialect: Dialect):
    if t.kind == 'word' and t.upper in dialect.raw_refused:
        raise Finding('E-EMB-002', '`' + t.upper + '` cannot run in a block: the data kit manages connections, transactions and the database\'s settings',
                      t.start, {'construct': t.upper})


class Parser:
    def __init__(self, toks, dialect: Dialect):
        self.toks, self.i, self.dialect = toks, 0, dialect

    # -- helpers
    @property
    def tok(self) -> Tok:
        return self.toks[self.i]

    def peek(self, k=1) -> Tok:
        return self.toks[min(self.i + k, len(self.toks) - 1)]

    def word(self, *words) -> bool:
        return self.tok.kind == 'word' and self.tok.upper in words

    def take(self, *words) -> Optional[Tok]:
        if self.word(*words):
            t = self.tok
            self.i += 1
            return t
        return None

    def take_op(self, op) -> Optional[Tok]:
        if self.tok.kind == 'op' and self.tok.text == op:
            t = self.tok
            self.i += 1
            return t
        return None

    def found(self, t: Tok) -> str:
        return 'the end of the statement' if t.kind == 'eof' else ('a hole' if t.kind == 'hole' else '`' + t.text + '`')

    def unsupported(self, construct: str, at: int):
        raise Finding('E-EMB-002', construct + ' is outside the ' + self.dialect.tag + ' binding: ' + RAW_HINT, at,
                      {'construct': construct.replace('`', '')})

    def other(self, t: Tok):
        """Refuse a token the inventory does not have, naming its construct."""
        if t.kind == 'param':
            raise Finding('E-EMB-002', 'a parameter written by hand (`' + t.text + '`): write `${value}`', t.start,
                          {'construct': 'parameter'})
        if t.kind == 'bqname':
            self.unsupported('a name in backticks or brackets', t.start)
        if t.kind == 'blob':
            self.unsupported('a blob literal', t.start)
        if t.kind == 'op':
            if t.text == ';':
                semicolon(t)
            if t.text in ('->', '->>'):
                self.unsupported('a JSON operator', t.start)
            if t.text == '::':
                self.unsupported('a `::` cast', t.start)
            if t.text in ('&', '|', '~', '<<', '>>'):
                self.unsupported('the bitwise operator `' + t.text + '`', t.start)
        if t.kind == 'word':
            u = t.upper
            if u in OTHER_WORDS:
                self.unsupported(OTHER_WORDS[u], t.start)
            if u == 'WITH':
                self.unsupported('`WITH`', t.start)
            if u in CONSTANT_WORDS:
                self.unsupported('`' + u + '`', t.start)

    def expect(self, what: str, *words, op=None) -> Tok:
        t = self.take_op(op) if op else self.take(*words)
        if t is None:
            self.other(self.tok)
            if self.tok.kind == 'hole' and what.startswith(('a name', 'a table', 'a column')):
                raise Finding('E-EMB-003', 'a hole cannot stand where a name or keyword must', self.tok.start, {})
            raise Finding('E-EMB-002', 'expected ' + what + ', found ' + self.found(self.tok), self.tok.start,
                          {'construct': self.tok.text})
        return t

    def name(self, what: str):
        t = self.tok
        if t.kind == 'word' and t.upper not in CLAUSE_WORDS:
            self.i += 1
            return t.text, t.start, False
        if t.kind == 'qname':
            self.i += 1
            return t.value, t.start, True
        if t.kind == 'hole':
            raise Finding('E-EMB-003', 'a hole cannot stand where a name or keyword must', t.start, {})
        self.other(t)
        raise Finding('E-EMB-002', 'expected ' + what + ', found ' + self.found(t), t.start, {'construct': t.text})

    # -- statements
    def statement(self) -> Statement:
        t = self.tok
        if t.kind == 'eof':
            raise Finding('E-EMB-002', 'a block needs one statement', t.start, {'construct': 'empty'})
        if self.word('SELECT'):
            st = self.select()
        elif self.word('INSERT'):
            st = self.insert()
        elif self.word('UPDATE'):
            st = self.update()
        elif self.word('DELETE'):
            st = self.delete()
        else:
            self.other(t)
            refused_first_word(t, self.dialect)
            if t.kind == 'word' and t.upper == 'REPLACE':
                self.unsupported('`REPLACE`', t.start)
            if t.kind == 'word' and t.upper == 'VALUES':
                self.unsupported('a `VALUES` statement', t.start)
            construct = '`' + t.text.upper() + '`' if t.kind == 'word' else self.found(t)
            raise Finding('E-EMB-002', construct + ' is outside the ' + self.dialect.tag + ' binding, which takes one SELECT, INSERT, UPDATE or DELETE: ' + RAW_HINT,
                          t.start, {'construct': t.text.upper() if t.kind == 'word' else t.text})
        if self.tok.kind != 'eof':
            t = self.tok
            self.other(t)
            raise Finding('E-EMB-002', 'expected the end of the statement, found ' + self.found(t), t.start, {'construct': t.text})
        return st

    def result_columns(self, st: Statement):
        while True:
            at = self.tok.start
            if self.take_op('*'):
                st.columns.append(ResultColumn(at, star=True))
            elif self.tok.kind in ('word', 'qname') and self.peek().kind == 'op' and self.peek().text == '.' \
                    and self.peek(2).kind == 'op' and self.peek(2).text == '*':
                qualifier, _, _ = self.name('a table')
                self.i += 2
                st.columns.append(ResultColumn(at, star=True, qualifier=qualifier))
            else:
                rc = ResultColumn(at, self.expr())
                if self.take('AS'):
                    rc.alias_at = self.tok.start
                    rc.alias, _, _ = self.name('a column alias')
                elif self.tok.kind in ('word', 'qname') and not (self.tok.kind == 'word' and self.tok.upper in CLAUSE_WORDS | set(OTHER_WORDS) | {'WITH'}):
                    rc.alias_at = self.tok.start
                    rc.alias, _, _ = self.name('a column alias')
                st.columns.append(rc)
            if not self.take_op(','):
                break

    def table(self, join='') -> TableRef:
        if self.take_op('('):
            if self.word('SELECT'):
                self.unsupported('a subquery', self.toks[self.i - 1].start)
            self.unsupported('a parenthesised join', self.toks[self.i - 1].start)
        name, at, _ = self.name('a table')
        if self.tok.kind == 'op' and self.tok.text == '.':
            self.unsupported('a schema-qualified table', self.tok.start)
        if self.tok.kind == 'op' and self.tok.text == '(':
            self.unsupported('a table-valued function', self.tok.start)
        ref = TableRef(name, at, join=join)
        if self.take('AS'):
            ref.alias, _, _ = self.name('a table alias')
        elif self.tok.kind in ('word', 'qname') and not (self.tok.kind == 'word' and (self.tok.upper in CLAUSE_WORDS or self.tok.upper in OTHER_WORDS or self.tok.upper == 'WITH')):
            ref.alias, _, _ = self.name('a table alias')
        if self.word('INDEXED') or (self.word('NOT') and self.peek().kind == 'word' and self.peek().upper == 'INDEXED'):
            self.unsupported('`INDEXED BY`', self.tok.start)
        return ref

    def select(self) -> Statement:
        st = Statement('select', self.tok.start)
        self.i += 1
        if self.take('DISTINCT'):
            st.distinct = True
        elif self.word('ALL'):
            self.unsupported('`SELECT ALL`', self.tok.start)
        self.result_columns(st)
        self.expect('`FROM`', 'FROM')
        st.tables.append(self.table())
        while True:
            if self.tok.kind == 'op' and self.tok.text == ',':
                self.unsupported('another join form', self.tok.start)
            at = self.tok.start
            if self.take('JOIN'):
                kind = 'inner'
            elif self.take('INNER'):
                self.expect('`JOIN`', 'JOIN')
                kind = 'inner'
            elif self.take('LEFT'):
                self.take('OUTER')
                self.expect('`JOIN`', 'JOIN')
                kind = 'left'
            else:
                break
            ref = self.table(kind)
            if self.word('USING'):
                self.unsupported('another join form', self.tok.start)
            self.expect('`ON`', 'ON')
            ref.on = self.expr()
            st.tables.append(ref)
            del at
        if self.take('WHERE'):
            st.where = self.expr()
        if self.take('GROUP'):
            self.expect('`BY`', 'BY')
            st.group.append(self.expr())
            while self.take_op(','):
                st.group.append(self.expr())
            if self.take('HAVING'):
                st.having = self.expr()
        elif self.word('HAVING'):
            raise Finding('E-EMB-002', '`HAVING` needs `GROUP BY`', self.tok.start, {'construct': 'HAVING'})
        if self.word('WINDOW'):
            self.unsupported('a window function', self.tok.start)
        if self.word('UNION', 'INTERSECT', 'EXCEPT'):
            self.other(self.tok)
        if self.take('ORDER'):
            self.expect('`BY`', 'BY')
            while True:
                at = self.tok.start
                if self.tok.kind == 'int':
                    raise Finding('E-EMB-002', 'a column position in `ORDER BY`: name the column', at, {'construct': 'position'})
                e = self.expr()
                if not self.take('ASC'):
                    self.take('DESC')
                if self.take('NULLS'):
                    self.expect('`FIRST` or `LAST`', 'FIRST', 'LAST')
                st.order.append(e)
                if not self.take_op(','):
                    break
        if self.take('LIMIT'):
            st.limit = self.expr()
            if self.tok.kind == 'op' and self.tok.text == ',':
                self.unsupported('`LIMIT offset, count`', self.tok.start)
            if self.take('OFFSET'):
                st.offset = self.expr()
        return st

    def returning(self, st: Statement):
        if self.take('RETURNING'):
            st.returning = True
            self.result_columns(st)

    def or_clause(self):
        if self.word('OR'):
            self.unsupported('`OR ' + (self.peek().text.upper() if self.peek().kind == 'word' else '…') + '`', self.tok.start)

    def insert(self) -> Statement:
        st = Statement('insert', self.tok.start)
        self.i += 1
        self.or_clause()
        self.expect('`INTO`', 'INTO')
        name, at, _ = self.name('a table')
        if self.tok.kind == 'op' and self.tok.text == '.':
            self.unsupported('a schema-qualified table', self.tok.start)
        if self.word('AS'):
            self.unsupported('an alias in `INSERT`', self.tok.start)
        st.tables.append(TableRef(name, at))
        if self.word('DEFAULT'):
            self.unsupported('`DEFAULT VALUES`', self.tok.start)
        if self.word('SELECT', 'VALUES'):
            raise Finding('E-EMB-002', '`INSERT` names its columns: `INSERT INTO ' + name + ' (column, …) VALUES (…)`',
                          self.tok.start, {'construct': 'columns'})
        self.expect('`(`', op='(')
        while True:
            column, at, _ = self.name('a column')
            st.targets.append((column, at))
            if not self.take_op(','):
                break
        self.expect('`)`', op=')')
        if self.word('SELECT'):
            self.unsupported('`INSERT … SELECT`', self.tok.start)
        if self.word('DEFAULT'):
            self.unsupported('`DEFAULT VALUES`', self.tok.start)
        self.expect('`VALUES`', 'VALUES')
        while True:
            self.expect('`(`', op='(')
            row = [self.expr()]
            while self.take_op(','):
                row.append(self.expr())
            self.expect('`)`', op=')')
            st.rows.append((row, self.toks[self.i - 1].start))
            if not self.take_op(','):
                break
        if self.word('ON'):
            self.unsupported('`ON CONFLICT`', self.tok.start)
        self.returning(st)
        return st

    def update(self) -> Statement:
        st = Statement('update', self.tok.start)
        self.i += 1
        self.or_clause()
        name, at, _ = self.name('a table')
        if self.tok.kind == 'op' and self.tok.text == '.':
            self.unsupported('a schema-qualified table', self.tok.start)
        if self.word('AS'):
            self.unsupported('an alias in `UPDATE`', self.tok.start)
        st.tables.append(TableRef(name, at))
        self.expect('`SET`', 'SET')
        while True:
            if self.tok.kind == 'op' and self.tok.text == '(':
                self.unsupported('a column list in `SET`', self.tok.start)
            column, at, _ = self.name('a column')
            self.expect('`=`', op='=')
            st.targets.append((column, at, self.expr()))
            if not self.take_op(','):
                break
        if self.word('FROM'):
            self.unsupported('`UPDATE … FROM`', self.tok.start)
        if self.take('WHERE'):
            st.where = self.expr()
        self.returning(st)
        if self.word('ORDER', 'LIMIT'):
            self.unsupported('`' + self.tok.upper + '` in `UPDATE`', self.tok.start)
        return st

    def delete(self) -> Statement:
        st = Statement('delete', self.tok.start)
        self.i += 1
        self.expect('`FROM`', 'FROM')
        name, at, _ = self.name('a table')
        if self.tok.kind == 'op' and self.tok.text == '.':
            self.unsupported('a schema-qualified table', self.tok.start)
        if self.word('AS'):
            self.unsupported('an alias in `DELETE`', self.tok.start)
        st.tables.append(TableRef(name, at))
        if self.take('WHERE'):
            st.where = self.expr()
        self.returning(st)
        if self.word('ORDER', 'LIMIT'):
            self.unsupported('`' + self.tok.upper + '` in `DELETE`', self.tok.start)
        return st

    # -- expressions, by SQLite's precedence: OR, AND, NOT, equality, comparison, + -, * / %, ||, unary
    def expr(self) -> Node:
        return self.or_expr()

    def binary_level(self, next_level, ops, words=()):
        left = next_level()
        while True:
            t = self.tok
            if (t.kind == 'op' and t.text in ops) or (t.kind == 'word' and t.upper in words):
                self.i += 1
                right = next_level()
                left = Node('binary', left.at, right.end, [left, right], op=t.upper if t.kind == 'word' else t.text, value=t.start)
            else:
                return left

    def or_expr(self):
        return self.binary_level(self.and_expr, (), ('OR',))

    def and_expr(self):
        return self.binary_level(self.not_expr, (), ('AND',))

    def not_expr(self):
        if self.word('NOT'):
            t = self.tok
            self.i += 1
            operand = self.not_expr()
            return Node('unary', t.start, operand.end, [operand], op='NOT')
        return self.equality()

    def equality(self):
        left = self.comparison()
        while True:
            t = self.tok
            negated = False
            if t.kind == 'op' and t.text in ('=', '==', '!=', '<>'):
                self.i += 1
                right = self.comparison()
                left = Node('binary', left.at, right.end, [left, right], op=t.text, value=t.start)
                continue
            if t.kind == 'word' and t.upper == 'IS':
                self.i += 1
                if self.take('NOT'):
                    negated = True
                if self.word('DISTINCT'):
                    self.unsupported('`IS DISTINCT FROM`', self.tok.start)
                right = self.comparison()
                left = Node('is', left.at, right.end, [left, right], negated=negated, value=t.start)
                continue
            if t.kind == 'word' and t.upper == 'NOT' and self.peek().kind == 'word' and self.peek().upper in ('LIKE', 'IN', 'BETWEEN', 'GLOB', 'REGEXP', 'MATCH', 'NULL'):
                if self.peek().upper == 'NULL':
                    self.unsupported('`NOT NULL` as an operator', t.start)
                self.i += 1
                negated = True
                t = self.tok
            if t.kind == 'word' and t.upper == 'LIKE':
                self.i += 1
                right = self.comparison()
                if self.word('ESCAPE'):
                    self.unsupported('`ESCAPE`', self.tok.start)
                left = Node('like', left.at, right.end, [left, right], negated=negated, value=t.start)
                continue
            if t.kind == 'word' and t.upper == 'IN':
                self.i += 1
                open_ = self.expect('`(`', op='(')
                if self.word('SELECT'):
                    self.unsupported('a subquery', self.tok.start)
                if self.tok.kind == 'op' and self.tok.text == ')':
                    raise Finding('E-EMB-002', '`IN` needs at least one value', self.tok.start, {'construct': 'IN'})
                items = [self.expr()]
                while self.take_op(','):
                    items.append(self.expr())
                close = self.expect('`)`', op=')')
                left = Node('in', left.at, close.end, [left] + items, negated=negated, value=t.start)
                del open_
                continue
            if t.kind == 'word' and t.upper == 'BETWEEN':
                self.i += 1
                lo = self.comparison()
                self.expect('`AND`', 'AND')
                hi = self.comparison()
                left = Node('between', left.at, hi.end, [left, lo, hi], negated=negated, value=t.start)
                continue
            if t.kind == 'word' and t.upper in ('GLOB', 'REGEXP', 'MATCH', 'ISNULL', 'NOTNULL', 'COLLATE', 'ESCAPE', 'ILIKE'):
                self.other(t)
            return left

    def comparison(self):
        return self.binary_level(self.additive, ('<', '<=', '>', '>='))

    def additive(self):
        left = self.binary_level(self.multiplicative, ('+', '-'))
        t = self.tok
        if t.kind == 'op' and t.text in ('&', '|', '<<', '>>'):
            self.other(t)
        return left

    def multiplicative(self):
        return self.binary_level(self.concat, ('*', '/', '%'))

    def concat(self):
        left = self.unary()
        while True:
            t = self.tok
            if t.kind == 'op' and t.text == '||':
                self.i += 1
                right = self.unary()
                left = Node('binary', left.at, right.end, [left, right], op='||', value=t.start)
            elif t.kind == 'op' and t.text in ('->', '->>', '::'):
                self.other(t)
            elif t.kind == 'word' and t.upper == 'COLLATE':
                self.other(t)
            else:
                return left

    def unary(self):
        t = self.tok
        if t.kind == 'op' and t.text in ('-', '+'):
            self.i += 1
            operand = self.unary()
            if operand.kind == 'lit' and operand.op in ('int', 'real'):
                # a signed number is one literal, so `-5` is checked against a column as `5` is
                return Node('lit', t.start, operand.end, op=operand.op, value=-operand.value if t.text == '-' else operand.value,
                            name=('-' if t.text == '-' else '') + operand.name)
            return Node('unary', t.start, operand.end, [operand], op=t.text)
        if t.kind == 'op' and t.text == '~':
            self.other(t)
        return self.primary()

    def primary(self) -> Node:
        t = self.tok
        if t.kind == 'hole':
            self.i += 1
            return Node('hole', t.start, t.end, value=t.value)
        if t.kind in ('int', 'real'):
            self.i += 1
            return Node('lit', t.start, t.end, op=t.kind, value=t.value, name=t.text)
        if t.kind == 'str':
            self.i += 1
            return Node('lit', t.start, t.end, op='str', value=t.value)
        if t.kind == 'op' and t.text == '(':
            self.i += 1
            if self.word('SELECT'):
                self.unsupported('a subquery', self.tok.start)
            inner = self.expr()
            if self.tok.kind == 'op' and self.tok.text == ',':
                self.unsupported('a row value', self.tok.start)
            close = self.expect('`)`', op=')')
            inner = Node('paren', t.start, close.end, [inner])
            return inner
        if t.kind == 'word':
            u = t.upper
            if u == 'NULL':
                self.i += 1
                return Node('null', t.start, t.end)
            if u in ('TRUE', 'FALSE'):
                self.i += 1
                return Node('bool', t.start, t.end, value=u == 'TRUE')
            if u == 'CASE':
                return self.case()
            if u == 'CAST':
                return self.cast()
            if u == 'EXISTS':
                self.unsupported('a subquery', t.start)
            if u in CONSTANT_WORDS:
                self.unsupported('`' + u + '`', t.start)
            if u in ('SELECT',):
                self.unsupported('a subquery', t.start)
            if self.peek().kind == 'op' and self.peek().text == '(':
                return self.call()
        if t.kind in ('word', 'qname') and not (t.kind == 'word' and t.upper in CLAUSE_WORDS):
            first, at, quoted = self.name('a column')
            if self.tok.kind == 'op' and self.tok.text == '.':
                self.i += 1
                second, at2, quoted2 = self.name('a column')
                if self.tok.kind == 'op' and self.tok.text == '.':
                    self.unsupported('a schema-qualified column', self.tok.start)
                return Node('col', at, self.toks[self.i - 1].end, name=second, qualifier=first, quoted=quoted2, value=at2)
            return Node('col', at, self.toks[self.i - 1].end, name=first, quoted=quoted, value=at)
        self.other(t)
        raise Finding('E-EMB-002', 'expected an expression, found ' + self.found(t), t.start, {'construct': t.text})

    def case(self) -> Node:
        t = self.tok
        self.i += 1
        base = None
        if not self.word('WHEN'):
            base = self.expr()
        arms = []
        while self.take('WHEN'):
            condition = self.expr()
            self.expect('`THEN`', 'THEN')
            arms.append((condition, self.expr()))
        if not arms:
            raise Finding('E-EMB-002', 'expected `WHEN`, found ' + self.found(self.tok), self.tok.start, {'construct': self.tok.text})
        otherwise = self.expr() if self.take('ELSE') else None
        end = self.expect('`END`', 'END')
        return Node('case', t.start, end.end, value=(base, arms, otherwise))

    def cast(self) -> Node:
        t = self.tok
        self.i += 1
        self.expect('`(`', op='(')
        inner = self.expr()
        self.expect('`AS`', 'AS')
        target = self.tok
        if target.kind != 'word' or target.upper not in ('INTEGER', 'REAL', 'TEXT'):
            if target.kind == 'word':
                self.unsupported('`CAST` to `' + target.text.upper() + '`', target.start)
            raise Finding('E-EMB-002', 'expected `INTEGER`, `REAL` or `TEXT`, found ' + self.found(target), target.start, {'construct': target.text})
        self.i += 1
        close = self.expect('`)`', op=')')
        return Node('cast', t.start, close.end, [inner], op=target.upper)

    def call(self) -> Node:
        t = self.tok
        name = t.upper
        if name not in self.dialect.functions:
            self.unsupported('the function `' + name + '`', t.start)
        self.i += 2
        node = Node('call', t.start, 0, name=name)
        if name == 'COUNT' and self.tok.kind == 'op' and self.tok.text == '*':
            self.i += 1
            node.op = '*'
        else:
            if self.take('DISTINCT'):
                if name != 'COUNT':
                    self.unsupported('`DISTINCT` in `' + name + '`', self.toks[self.i - 1].start)
                node.distinct = True
            if self.tok.kind == 'op' and self.tok.text == ')':
                raise Finding('E-EMB-002', '`' + name + '` needs an argument', self.tok.start, {'construct': name})
            node.args.append(self.expr())
            while self.take_op(','):
                node.args.append(self.expr())
        close = self.expect('`)`', op=')')
        node.end = close.end
        if self.word('OVER', 'FILTER'):
            self.other(self.tok)
        arity = len(node.args)
        if name in ('COUNT', 'SUM', 'TOTAL', 'AVG', 'LOWER', 'UPPER', 'TRIM', 'LENGTH', 'ABS') and arity > 1:
            self.unsupported('`' + name + '` of ' + str(arity) + ' arguments', t.start)
        if name == 'COALESCE' and arity < 2:
            raise Finding('E-EMB-002', '`COALESCE` needs at least two arguments', t.start, {'construct': name})
        return node


# ---- the checker ----------------------------------------------------------------------------------------------

@dataclass
class Typed:
    """An expression's type. `t` is None for a hole, a literal or NULL until its context gives one."""
    t: Optional[SqlType]
    nullable: bool
    node: Node
    aggregate: bool = False


def literal_text(node) -> str:
    if node.kind == 'bool':
        return '`' + ('TRUE' if node.value else 'FALSE') + '`'
    if node.kind == 'null':
        return '`NULL`'
    if node.op == 'str':
        return "`'" + node.value.replace("'", "''") + "'`"
    return '`' + node.name + '`'


def describe(node: Node, holes) -> str:
    if node.kind in ('lit', 'bool', 'null'):
        return literal_text(node)
    if node.kind == 'hole':
        return 'hole of type ' + show(*holes[node.value])
    if node.kind == 'col':
        return 'column `' + (node.qualifier + '.' if node.qualifier else '') + node.name + '`'
    if node.kind == 'paren':
        return describe(node.args[0], holes)
    return 'an expression'


def levenshtein(a: str, b: str) -> int:
    prev = list(range(len(b) + 1))
    for i in range(1, len(a) + 1):
        cur = [i] * (len(b) + 1)
        for j in range(1, len(b) + 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (0 if a[i - 1] == b[j - 1] else 1))
        prev = cur
    return prev[len(b)]


def nearest(name: str, options) -> list:
    """Candidates within two edits, nearest first; ties keep their order."""
    scored = sorted(((levenshtein(name.lower(), o.lower()), k, o) for k, o in enumerate(options) if o.lower() != name.lower()))
    return [o for d, _, o in scored if d <= 2]


class Checker:
    def __init__(self, dialect: Dialect, holes, tables, expected: Expected):
        self.dialect, self.holes, self.tables, self.expected = dialect, holes, tables, expected
        self.scope = []                # (label, TableRef)
        self.grouped = False
        self.where = ''                # the clause being typed, for the aggregate rule
        self.st: Optional[Statement] = None

    def bad(self, code, message, at, **fields):
        raise Finding(code, message, at, fields)

    # -- names
    def find_table(self, ref: TableRef):
        found = [t for t in self.tables if t.name.lower() == ref.name.lower()]
        if not found:
            names = [t.name for t in self.tables]
            close = nearest(ref.name, names)
            hint = '; did you mean `' + close[0] + '`?' if close else '; import the model that declares it'
            raise Finding('E-NAM-001', 'no model this module sees has table `' + ref.name + '`' + hint, ref.at,
                          {'name': ref.name, 'candidates': close})
        ref.table = found[0]

    def column_of(self, table: Table, name: str) -> Optional[Column]:
        return next((c for c in table.columns if c.storage.lower() == name.lower()), None)

    def resolve(self, node: Node, aliases=()):
        """Resolve one column reference against the scope (and, in ORDER BY, the result aliases)."""
        at = node.value
        if node.qualifier:
            entry = next((ref for label, ref in self.scope if label.lower() == node.qualifier.lower()), None)
            if entry is None:
                labels = [label for label, _ in self.scope]
                raise Finding('E-NAM-001', 'no table or alias `' + node.qualifier + '` in this statement', node.at,
                              {'name': node.qualifier, 'candidates': nearest(node.qualifier, labels)})
            column = self.column_of(entry.table, node.name)
            if column is None:
                close = nearest(node.name, [c.storage for c in entry.table.columns])
                if node.quoted:
                    self.unsupported_quoted(node, at)
                hint = '; did you mean `' + close[0] + '`?' if close else ''
                raise Finding('E-NAM-001', 'no column `' + node.name + '` in `' + entry.table.name + '`' + hint, at,
                              {'name': node.name, 'candidates': close})
            node.column, node.source = column, entry
            return
        matches = [(label, ref, self.column_of(ref.table, node.name)) for label, ref in self.scope]
        matches = [m for m in matches if m[2] is not None]
        if len(matches) > 1:
            options = [label + '.' + column.storage for label, _, column in matches]
            raise Finding('E-NAM-001', 'column `' + node.name + '` is in more than one table: qualify it as ' + ' or '.join('`' + o + '`' for o in options),
                          at, {'name': node.name, 'candidates': options})
        if matches:
            node.column, node.source = matches[0][2], matches[0][1]
            return
        alias = next((rc for rc in aliases if rc.alias and rc.alias.lower() == node.name.lower()), None)
        if alias is not None:
            node.alias_of = alias
            return
        if node.quoted:
            self.unsupported_quoted(node, at)
        options = [c.storage for _, ref in self.scope for c in ref.table.columns] + [rc.alias for rc in aliases if rc.alias]
        close = nearest(node.name, options)
        where = ' and '.join('`' + ref.table.name + '`' for _, ref in self.scope) if self.scope else 'this clause, which sees no table'
        hint = '; did you mean `' + close[0] + '`?' if close else ''
        raise Finding('E-NAM-001', 'no column `' + node.name + '` in ' + where + hint, at, {'name': node.name, 'candidates': close})

    def unsupported_quoted(self, node, at):
        raise Finding('E-EMB-002', 'the double-quoted name `"' + node.name + '"` names nothing (SQLite would read it as a string): write a string in single quotes',
                      at, {'construct': 'a double-quoted name that names nothing'})

    def walk(self, node, visit):
        if node is None:
            return
        visit(node)
        if node.kind == 'case':
            base, arms, otherwise = node.value
            self.walk(base, visit)
            for c, r in arms:
                self.walk(c, visit)
                self.walk(r, visit)
            self.walk(otherwise, visit)
        for a in node.args:
            self.walk(a, visit)

    def resolve_all(self, nodes, aliases=()):
        refs = []
        for n in nodes:
            self.walk(n, lambda x: refs.append(x) if x.kind == 'col' else None)
        for ref in sorted(refs, key=lambda r: r.at):
            self.resolve(ref, aliases)

    def password(self, column: Column, at):
        if column.type.kind == 'password':
            raise Finding('E-EMB-004', 'column `' + column.storage + '` holds a PasswordHash: read and write it through its model', at,
                          {'column': column.storage})

    # -- typing helpers
    def hole(self, node):
        return self.holes[node.value]

    def check_hole_family(self, node: Node, want: SqlType, wanted: Node, allow_optional=False):
        t, optional = self.hole(node)
        if optional and not allow_optional:
            self.bad('E-EMB-004', 'a NULL is never equal: compare an optional value with IS', node.at,
                     expected=want.show(), found=show(t, optional))
        if not self.same_family(t, want):
            self.bad('E-EMB-004', describe(node, self.holes) + ' compared with ' + describe(wanted, self.holes) + ' of type ' + want.show(),
                     node.at, expected=want.show(), found=show(t, optional))

    def same_family(self, a: SqlType, b: SqlType) -> bool:
        """Two types may be compared: integers with integers or Float; text with text; Bool with Bool; an enum or
        newtype only with itself."""
        if a.kind in ('nominal', 'enum') or b.kind in ('nominal', 'enum'):
            return a.kind == b.kind and a.identity == b.identity
        if a.base in ('Int', 'Float') and b.base in ('Int', 'Float'):
            return True
        return a.base == b.base

    def literal_fits_compare(self, node: Node, want: SqlType, other: Node):
        """A literal compared with a typed operand takes its type (LR 16.3)."""
        kind = node.op if node.kind == 'lit' else node.kind
        if want.kind == 'enum' and kind == 'str':
            if node.value not in want.variants:
                self.bad('E-EMB-004', self.lit_text(node) + ' is not a variant of ' + want.ident + ' (' + ', '.join(want.variants) + ')',
                         node.at, expected=want.show(), found=self.lit_text(node).strip('`'))
            return
        if want.kind == 'enum':
            self.bad('E-EMB-004', self.lit_text(node) + ' compared with ' + describe(other, self.holes) + ' of type ' + want.show(),
                     node.at, expected=want.show(), found=self.literal_type(node).show())
        ok = {'int': want.base in ('Int', 'Float'), 'real': want.base in ('Int', 'Float') and want.kind == 'plain',
              'str': want.base == 'String', 'bool': want.base == 'Bool'}[kind]
        if want.kind == 'nominal' and kind == 'real':
            ok = False
        if not ok:
            self.bad('E-EMB-004', self.lit_text(node) + ' compared with ' + describe(other, self.holes) + ' of type ' + want.show(),
                     node.at, expected=want.show(), found=self.literal_type(node).show())

    def lit_text(self, node):
        return literal_text(node)

    def literal_type(self, node) -> SqlType:
        if node.kind == 'bool':
            return BOOL
        return {'int': INT(), 'real': FLOAT, 'str': STRING}[node.op]

    def pending(self, x: Typed) -> bool:
        return x.t is None

    def settle(self, x: Typed, want: SqlType, other: Node, allow_optional=False):
        """Give a pending operand (hole, literal, NULL) the type its context has."""
        node = x.node
        if node.kind == 'paren':
            return self.settle(Typed(None, x.nullable, node.args[0]), want, other, allow_optional)
        if node.kind == 'hole':
            self.check_hole_family(node, want, other, allow_optional)
        elif node.kind == 'null':
            if not allow_optional:
                self.bad('E-EMB-004', 'a NULL is never equal: write `IS NULL`', node.at, expected=want.show(), found='NULL')
        elif node.kind in ('lit', 'bool'):
            self.literal_fits_compare(node, want, other)

    def default(self, x: Typed) -> Typed:
        """A pending operand with no context: a literal takes its own type; a hole or NULL has none."""
        node = x.node
        while node.kind == 'paren':
            node = node.args[0]
        if node.kind in ('lit', 'bool'):
            return Typed(self.literal_type(node), False, x.node)
        if node.kind == 'hole':
            self.bad('E-EMB-003', 'a hole needs a typed context: compare it with a column, or `CAST(${x} AS INTEGER)`', node.at)
        self.bad('E-EMB-004', '`NULL` needs a typed context: it may stand only where an optional value may', node.at, found='NULL')

    def compare(self, a: Typed, b: Typed, at_node: Node, allow_optional=False) -> bool:
        """Check two operands are of one family; return whether the result may be NULL."""
        if self.pending(a) and self.pending(b):
            na, nb = self.bare(a.node), self.bare(b.node)
            if na.kind in ('lit', 'bool') and nb.kind not in ('lit', 'bool'):
                a = self.default(a)
            elif na.kind in ('lit', 'bool') and nb.kind in ('lit', 'bool'):
                a = self.default(a)
            elif nb.kind in ('lit', 'bool'):
                b = self.default(b)
            elif na.kind == 'hole':
                self.default(a)
            elif nb.kind == 'hole':
                self.default(b)
            else:
                self.default(a)
        if self.pending(a):
            self.settle(a, b.t, b.node, allow_optional)
            nullable = b.nullable or self.hole_optional(a.node)
        elif self.pending(b):
            self.settle(b, a.t, a.node, allow_optional)
            nullable = a.nullable or self.hole_optional(b.node)
        else:
            if not self.same_family(a.t, b.t):
                self.bad('E-EMB-004', describe(a.node, self.holes) + ' of type ' + a.t.show() + ' compared with ' + describe(b.node, self.holes) + ' of type ' + b.t.show(),
                         b.node.at, expected=a.t.show(), found=b.t.show())
            nullable = a.nullable or b.nullable
        return nullable

    def bare(self, node):
        while node.kind == 'paren':
            node = node.args[0]
        return node

    def hole_optional(self, node):
        node = self.bare(node)
        return node.kind == 'null' or (node.kind == 'hole' and self.hole(node)[1])

    def need_bool(self, x: Typed, what: str) -> Typed:
        if self.pending(x):
            node = self.bare(x.node)
            if node.kind == 'hole':
                self.bad('E-EMB-003', 'a hole needs a typed context: compare it with a column, or `CAST(${x} AS INTEGER)`', node.at)
            x = self.default(x)
        if x.t.base != 'Bool' or x.t.kind != 'plain':
            self.bad('E-EMB-004', what + ' takes a Bool; found ' + describe(x.node, self.holes) + ' of type ' + x.t.show(), x.node.at,
                     expected='Bool', found=x.t.show())
        return x

    def number(self, x: Typed, op: str, other: Optional[Typed]) -> Typed:
        """An arithmetic operand: an integer type, or Float; a hole beside a typed number."""
        if self.pending(x):
            node = self.bare(x.node)
            if node.kind == 'hole':
                t, optional = self.hole(node)
                if other is None or self.pending(other):
                    self.bad('E-EMB-003', 'a hole needs a typed context: compare it with a column, or `CAST(${x} AS INTEGER)`', node.at)
                if (t.base == 'Float' and other.t.base != 'Float') or t.base not in ('Int', 'Float') or t.kind == 'enum':
                    self.bad('E-EMB-004', '`' + op + '` takes numbers: an integer type, or Float beside a Float; found ' + describe(node, self.holes),
                             node.at, expected=other.t.plain().show(), found=show(t, optional))
                return Typed(t, optional, x.node)
            if node.kind == 'null':
                self.bad('E-EMB-004', '`NULL` needs a typed context: it may stand only where an optional value may', node.at, found='NULL')
            x = self.default(x)
        if x.t.base not in ('Int', 'Float') or x.t.kind == 'enum':
            self.bad('E-EMB-004', '`' + op + '` takes numbers; found ' + describe(x.node, self.holes) + ' of type ' + x.t.show(), x.node.at,
                     expected='Int', found=x.t.show())
        return x

    def text(self, x: Typed, op: str, other: Optional[Typed]) -> Typed:
        if self.pending(x):
            node = self.bare(x.node)
            if node.kind == 'hole':
                t, optional = self.hole(node)
                if t.base != 'String' or t.kind != 'plain':
                    self.bad('E-EMB-004', '`' + op + '` takes text: a hole here is a String or StringView; found ' + describe(node, self.holes),
                             node.at, expected='String', found=show(t, optional))
                return Typed(t, optional, x.node)
            if node.kind == 'null':
                self.bad('E-EMB-004', '`NULL` needs a typed context: it may stand only where an optional value may', node.at, found='NULL')
            x = self.default(x)
        if x.t.base != 'String':
            self.bad('E-EMB-004', '`' + op + '` takes text; found ' + describe(x.node, self.holes) + ' of type ' + x.t.show(), x.node.at,
                     expected='String', found=x.t.show())
        return x

    def common(self, items: list, what: str, at: int):
        """The common type of CASE results and of COALESCE, MIN and MAX arguments."""
        concrete = [x for x in items if not self.pending(x)]
        from_literal = not concrete
        if from_literal:
            literal = next((x for x in items if self.bare(x.node).kind in ('lit', 'bool')), None)
            if literal is None:
                first = next((x for x in items if self.bare(x.node).kind == 'hole'), items[0])
                self.default(first)
            concrete = [self.default(literal)]
        t = concrete[0].t
        lo, hi = t.bounds() if t.base in ('Int', 'String') and t.kind == 'plain' else (None, None)
        bounded = t.kind == 'plain' and (t.lo is not None or t.hi is not None)
        if from_literal and t.base in ('Int', 'String') and self.bare(concrete[0].node).kind == 'lit':
            # only literals: their hull, so `CASE … THEN 1 ELSE 3 END` is Int<1..3>
            value = self.bare(concrete[0].node).value
            lo = hi = value if t.base == 'Int' else len(value)
            bounded = True
        for x in concrete[1:]:
            if x.t.identity != t.identity or x.t.kind != t.kind:
                self.bad('E-EMB-004', 'the ' + what + ' have different types: ' + t.show() + ' and ' + x.t.show(), x.node.at,
                         expected=t.show(), found=x.t.show())
            if t.kind == 'plain':
                if x.t.lo is None and x.t.hi is None:
                    bounded = False
                xl, xh = x.t.bounds()
                lo = None if lo is None or xl is None else min(lo, xl)
                hi = None if hi is None or xh is None else max(hi, xh)
        for x in items:
            if self.pending(x):
                node = self.bare(x.node)
                self.settle(x, t, concrete[0].node, allow_optional=True)
                if node.kind == 'lit' and node.op == 'real' and t.base == 'Int':
                    self.bad('E-EMB-004', 'the ' + what + ' have different types: ' + t.show() + ' and Float', node.at,
                             expected=t.show(), found='Float')
                if node.kind == 'lit' and t.kind == 'nominal' and node.op in ('int', 'str'):
                    measure = node.value if node.op == 'int' else len(node.value)
                    if not within((measure, measure), t.bounds()):
                        raise Finding('E-REF-001', self.lit_text(node) + ' is not within ' + t.show(), node.at,
                                      {'required_range': t.show(), 'proved_interval': interval((measure, measure)), 'widening_point': ''}, 'violated')
                if node.kind == 'lit' and t.kind == 'plain' and t.base == 'Int' and node.op == 'int':
                    lo = None if lo is None else min(lo, node.value)
                    hi = None if hi is None else max(hi, node.value)
                elif node.kind == 'lit' and t.kind == 'plain' and t.base == 'String':
                    n = len(node.value)
                    lo = None if lo is None else min(lo, n)
                    hi = None if hi is None else max(hi, n)
                elif node.kind == 'hole' and t.kind == 'plain':
                    ht, _ = self.hole(node)
                    if ht.identity != t.identity:
                        self.bad('E-EMB-004', 'the ' + what + ' have different types: ' + t.show() + ' and ' + ht.show(), node.at,
                                 expected=t.show(), found=ht.show())
                    hl, hh = ht.bounds()
                    if ht.lo is None and ht.hi is None:
                        bounded = False
                    lo = None if lo is None or hl is None else min(lo, hl)
                    hi = None if hi is None or hh is None else max(hi, hh)
        if t.kind == 'plain':
            if not bounded:
                return SqlType(t.ident, t.base)
            natural = SqlType(t.ident, t.base).bounds()
            return SqlType(t.ident, t.base, lo=None if lo == natural[0] else lo, hi=None if hi == natural[1] else hi)
        return t

    # -- expressions
    def infer(self, node: Node) -> Typed:
        k = node.kind
        if k in ('hole', 'lit', 'bool', 'null'):
            return Typed(None, False, node)
        if k == 'paren':
            inner = self.infer(node.args[0])
            return Typed(inner.t, inner.nullable, node if inner.t is None else inner.node, inner.aggregate)
        if k == 'col':
            if node.alias_of is not None:
                rc = node.alias_of
                return Typed(rc.typed.t, rc.typed.nullable, node)
            column = node.column
            self.password(column, node.value)
            nullable = column.nullable or node.source.join == 'left'
            return Typed(column.type, nullable, node)
        if k == 'unary':
            operand = self.infer(node.args[0])
            if node.op == 'NOT':
                x = self.need_bool(operand, '`NOT`')
                return Typed(BOOL, x.nullable, node, operand.aggregate)
            if self.pending(operand):
                self.default(operand)
            x = self.number(operand, node.op, None)
            return Typed(x.t.plain(), x.nullable, node, operand.aggregate)
        if k == 'binary':
            a, b = self.infer(node.args[0]), self.infer(node.args[1])
            agg = a.aggregate or b.aggregate
            op = node.op
            if op in ('AND', 'OR'):
                a = self.need_bool(a, '`' + op + '`')
                b = self.need_bool(b, '`' + op + '`')
                return Typed(BOOL, a.nullable or b.nullable, node, agg)
            if op in ('=', '==', '!=', '<>', '<', '<=', '>', '>='):
                nullable = self.compare(a, b, node)
                return Typed(BOOL, nullable, node, agg)
            if op == '||':
                if self.pending(a) and self.pending(b) and self.bare(a.node).kind == 'hole' and self.bare(b.node).kind == 'hole':
                    pass
                a2 = self.text(a, '||', b)
                b2 = self.text(b, '||', a)
                return Typed(STRING, a2.nullable or b2.nullable, node, agg)
            # arithmetic: a literal takes its own type; a hole needs a number beside it
            if self.pending(a) and self.bare(a.node).kind in ('lit', 'bool'):
                a = self.default(a)
            if self.pending(b) and self.bare(b.node).kind in ('lit', 'bool'):
                b = self.default(b)
            if self.pending(a) and self.pending(b):
                self.default(a)
            if self.pending(a):
                b = self.number(b, op, None)
                a = self.number(a, op, b)
            elif self.pending(b):
                a = self.number(a, op, None)
                b = self.number(b, op, a)
            else:
                a = self.number(a, op, None)
                b = self.number(b, op, None)
            base = 'Float' if 'Float' in (a.t.base, b.t.base) else 'Int'
            nullable = a.nullable or b.nullable
            if op in ('/', '%') and self.dialect.division_nullable:
                divisor = self.bare(b.node)
                lo, hi = b.t.bounds() if b.t.base == 'Int' else (None, None)
                if divisor.kind == 'lit':
                    lo = hi = divisor.value
                if divisor.kind == 'lit' and divisor.op == 'real':
                    nonzero = divisor.value != 0
                else:
                    nonzero = (lo is not None and lo > 0) or (hi is not None and hi < 0)
                nullable = nullable or not nonzero
            return Typed(SqlType(base, base), nullable, node, agg)
        if k == 'like':
            a, b = self.infer(node.args[0]), self.infer(node.args[1])
            for x in (a, b):
                bare = self.bare(x.node)
                if bare.kind == 'hole' and self.hole(bare)[1]:
                    self.bad('E-EMB-004', 'a NULL never matches: compare an optional value with IS', bare.at,
                             expected='String', found=show(*self.hole(bare)))
            a2 = self.text(a, 'LIKE', b)
            b2 = self.text(b, 'LIKE', a)
            return Typed(BOOL, a2.nullable or b2.nullable, node, a.aggregate or b.aggregate)
        if k in ('in', 'between'):
            left = self.infer(node.args[0])
            nullable, agg = False, left.aggregate
            for item in node.args[1:]:
                x = self.infer(item)
                nullable = self.compare(left, x, node) or nullable
                agg = agg or x.aggregate
            return Typed(BOOL, nullable, node, agg)
        if k == 'is':
            a, b = self.infer(node.args[0]), self.infer(node.args[1])
            if self.bare(b.node).kind == 'null':
                if self.pending(a) and self.bare(a.node).kind == 'hole':
                    self.default(a)
                return Typed(BOOL, False, node, a.aggregate)
            self.compare(a, b, node, allow_optional=True)
            return Typed(BOOL, False, node, a.aggregate or b.aggregate)
        if k == 'case':
            base, arms, otherwise = node.value
            agg = False
            if base is not None:
                b = self.infer(base)
                agg = b.aggregate
                for condition, _ in arms:
                    c = self.infer(condition)
                    agg = agg or c.aggregate
                    if self.pending(b) and self.pending(c):
                        self.default(b)
                    self.compare(b, c, condition)
            else:
                for condition, _ in arms:
                    c = self.need_bool(self.infer(condition), '`WHEN`')
                    agg = agg or c.aggregate
            results = [self.infer(r) for _, r in arms] + ([self.infer(otherwise)] if otherwise is not None else [])
            t = self.common(results, 'results of `CASE`', node.at)
            nullable = otherwise is None or any(r.nullable or self.hole_optional(r.node) for r in results)
            return Typed(t, nullable, node, agg or any(r.aggregate for r in results))
        if k == 'cast':
            inner = self.infer(node.args[0])
            target = {'INTEGER': INT(), 'REAL': FLOAT, 'TEXT': STRING}[node.op]
            if self.pending(inner):
                bare = self.bare(inner.node)
                if bare.kind == 'hole':
                    t, optional = self.hole(bare)
                    ok = (node.op == 'INTEGER' and t.base == 'Int' and t.kind != 'enum') or (node.op == 'REAL' and t.base in ('Int', 'Float') and t.kind != 'enum') or node.op == 'TEXT'
                    if not ok:
                        self.bad('E-EMB-004', '`CAST(… AS ' + node.op + ')` takes ' + ('an integer' if node.op == 'INTEGER' else 'a number') + '; found ' + describe(bare, self.holes),
                                 bare.at, expected=target.show(), found=show(t, optional))
                    return Typed(target, optional, node)
                if bare.kind == 'null':
                    return Typed(target, True, node)
                inner = self.default(inner)
            if node.op in ('INTEGER', 'REAL') and (inner.t.base not in ('Int', 'Float') or inner.t.kind == 'enum'):
                self.bad('E-EMB-004', '`CAST(… AS ' + node.op + ')` takes a number; found ' + describe(inner.node, self.holes) + ' of type ' + inner.t.show(),
                         inner.node.at, expected=target.show(), found=inner.t.show())
            return Typed(target, inner.nullable, node, inner.aggregate)
        if k == 'call':
            return self.call(node)
        raise AssertionError(k)

    def call(self, node: Node) -> Typed:
        name = node.name
        if name in AGGREGATES and (name not in ('MIN', 'MAX') or len(node.args) == 1):
            if self.where not in ('result', 'having', 'order'):
                self.bad('E-EMB-002', 'an aggregate (`' + name + '`) in ' + self.where_text() + ': aggregates stand in the result columns, `HAVING` and `ORDER BY`',
                         node.at, construct='aggregate')
            if self.in_aggregate:
                self.bad('E-EMB-002', 'an aggregate (`' + name + '`) inside another', node.at, construct='aggregate')
            self.in_aggregate = True
            try:
                if node.op == '*':
                    return Typed(COUNT_TYPE, False, node, True)
                x = self.infer(node.args[0])
                if self.pending(x):
                    bare = self.bare(x.node)
                    if bare.kind in ('lit', 'bool'):
                        x = self.default(x)
                    else:
                        self.default(x)
                if name == 'COUNT':
                    return Typed(COUNT_TYPE, False, node, True)
                nullable = x.nullable or not self.grouped
                if name in ('SUM', 'AVG', 'TOTAL'):
                    if x.t.base not in ('Int', 'Float') or x.t.kind == 'enum':
                        self.bad('E-EMB-004', '`' + name + '` takes a number; found ' + describe(x.node, self.holes) + ' of type ' + x.t.show(), x.node.at,
                                 expected='Int', found=x.t.show())
                    if self.dialect.numeric_sums and (name == 'AVG' or x.t.base == 'Int'):
                        self.bad('E-EMB-004', '`' + name + '` of ' + x.t.show() + ' gives numeric on ' + self.dialect.tag + ', which no Fortis column type holds', node.at,
                                 expected='Int', found='numeric')
                    if name == 'SUM':
                        return Typed(x.t.plain(), nullable, node, True)
                    return Typed(FLOAT, False if name == 'TOTAL' else nullable, node, True)
                return Typed(x.t, nullable, node, True)
            finally:
                self.in_aggregate = False
        args = [self.infer(a) for a in node.args]
        agg = any(a.aggregate for a in args)
        if name in ('MIN', 'MAX'):
            t = self.common(args, 'arguments of `' + name + '`', node.at)
            return Typed(t, any(a.nullable or self.hole_optional(a.node) for a in args), node, agg)
        if name == 'COALESCE':
            t = self.common(args, 'arguments of `COALESCE`', node.at)
            return Typed(t, all(a.nullable or self.hole_optional(a.node) for a in args), node, agg)
        x = args[0]
        if name in ('LOWER', 'UPPER', 'TRIM', 'LENGTH'):
            x = self.text(x, name, None)
            return Typed(STRING if name != 'LENGTH' else COUNT_TYPE, x.nullable, node, agg)
        if name == 'ABS':
            if self.pending(x) and self.bare(x.node).kind == 'hole':
                t, optional = self.hole(self.bare(x.node))
                if t.base not in ('Int', 'Float') or t.kind == 'enum':
                    self.bad('E-EMB-004', '`ABS` takes a number; found ' + describe(self.bare(x.node), self.holes), x.node.at,
                             expected='Int', found=show(t, optional))
                return Typed(t.plain(), optional, node, agg)
            x = self.number(x, 'ABS', None)
            return Typed(x.t.plain(), x.nullable, node, agg)
        raise AssertionError(name)

    in_aggregate = False

    def where_text(self):
        return {'where': '`WHERE`', 'on': '`ON`', 'group': '`GROUP BY`', 'limit': '`LIMIT` or `OFFSET`', 'set': '`SET`',
                'values': '`VALUES`', 'returning': '`RETURNING`'}.get(self.where, self.where)

    def typed(self, node: Node, where: str) -> Typed:
        self.where = where
        return self.infer(node)

    # -- writes
    def assign(self, node: Node, column: Column, table: Table):
        """A value written into a column: a hole or literal fits as to a `let`; a computed value by family."""
        want = column.type
        bare = self.bare(node)
        name = '`' + column.storage + '`'
        if bare.kind == 'hole':
            t, optional = self.hole(bare)
            if optional and not column.nullable:
                self.bad('E-EMB-004', describe(bare, self.holes) + ' may be null; column ' + name + ' is ' + want.show(), bare.at,
                         column=column.storage, expected=want.show(), found=show(t, optional))
            same = (t.kind == want.kind and t.identity == want.identity) or (t.kind == 'plain' and want.kind == 'plain' and t.base == want.base == 'String')
            if not same:
                self.bad('E-EMB-004', describe(bare, self.holes) + ' does not fit column ' + name + ' of type ' + show(want, column.nullable), bare.at,
                         column=column.storage, expected=show(want, column.nullable), found=show(t, optional))
            if want.kind == 'plain' and not within(t.bounds(), want.bounds()):
                raise Finding('E-REF-001', describe(bare, self.holes) + ' is not proved within column ' + name + "'s " + want.show() + ': narrow it first, `value as ' + want.show() + ' or fail`',
                              bare.at, {'required_range': want.show(), 'proved_interval': interval(t.bounds()), 'widening_point': ''},
                              'violated' if disjoint(t.bounds(), want.bounds()) else 'unproved')
            return
        if bare.kind == 'null':
            if not column.nullable:
                self.bad('E-EMB-004', '`NULL` into column ' + name + ', which is not optional', bare.at, column=column.storage,
                         expected=want.show(), found='NULL')
            return
        if bare.kind in ('lit', 'bool'):
            kind = bare.op if bare.kind == 'lit' else 'bool'
            if want.kind == 'enum':
                if kind != 'str' or bare.value not in want.variants:
                    self.bad('E-EMB-004', self.lit_text(bare) + ' is not a variant of ' + want.ident + ' (' + ', '.join(want.variants) + ')', bare.at,
                             column=column.storage, expected=want.show(), found=self.lit_text(bare).strip('`'))
                return
            ok = {'int': want.base in ('Int', 'Float'), 'real': want.base == 'Float', 'str': want.base == 'String', 'bool': want.base == 'Bool'}[kind]
            if not ok:
                self.bad('E-EMB-004', self.lit_text(bare) + ' does not fit column ' + name + ' of type ' + want.show(), bare.at,
                         column=column.storage, expected=want.show(), found=self.literal_type(bare).show())
            if want.base in ('Int', 'String') and kind in ('int', 'str'):
                measure = bare.value if kind == 'int' else len(bare.value)
                if not within((measure, measure), want.bounds()):
                    raise Finding('E-REF-001', self.lit_text(bare) + ' is not within column ' + name + "'s " + want.show(), bare.at,
                                  {'required_range': want.show(), 'proved_interval': interval((measure, measure)), 'widening_point': ''}, 'violated')
            return
        x = self.infer(node)
        if self.pending(x):
            x = self.default(x)
        if x.nullable and not column.nullable:
            self.bad('E-EMB-004', describe(x.node, self.holes) + ' may be NULL; column ' + name + ' is ' + want.show(), x.node.at,
                     column=column.storage, expected=want.show(), found=show(x.t, True))
        fits = want.base == x.t.base or (want.base == 'Float' and x.t.base == 'Int')
        if want.kind in ('nominal', 'enum') and x.t.kind in ('nominal', 'enum'):
            fits = want.identity == x.t.identity
        if not fits:
            self.bad('E-EMB-004', describe(x.node, self.holes) + ' of type ' + x.t.show() + ' does not fit column ' + name + ' of type ' + show(want, column.nullable),
                     x.node.at, column=column.storage, expected=show(want, column.nullable), found=show(x.t, x.nullable))

    # -- the statement
    def run(self, st: Statement):
        self.st = st
        # names: the tables, in order, then every column reference in order
        for ref in st.tables:
            self.find_table(ref)
        if st.kind == 'select':
            seen = {}
            for ref in st.tables:
                label = (ref.alias or ref.name).lower()
                if label in seen:
                    self.bad('E-EMB-002', 'two tables in this statement are named `' + (ref.alias or ref.name) + '`: give one an alias', ref.at,
                             construct='duplicate table')
                seen[label] = ref
            self.scope = [(ref.alias or ref.name, ref) for ref in st.tables]
        else:
            self.scope = [(st.tables[0].name, st.tables[0])]
        target = st.tables[0].table
        if st.kind == 'insert':
            names = []
            for column, at in st.targets:
                c = self.column_of(target, column)
                if c is None:
                    close = nearest(column, [c.storage for c in target.columns])
                    hint = '; did you mean `' + close[0] + '`?' if close else ''
                    raise Finding('E-NAM-001', 'no column `' + column + '` in `' + target.name + '`' + hint, at, {'name': column, 'candidates': close})
                if c.storage in names:
                    self.bad('E-EMB-002', 'column `' + c.storage + '` is named twice', at, construct='a column named twice')
                self.password(c, at)
                names.append(c.storage)
            values_scope, self.scope = self.scope, []
            self.resolve_all([e for row, _ in st.rows for e in row])
            self.scope = values_scope
        if st.kind == 'update':
            names = []
            for column, at, _ in st.targets:
                c = self.column_of(target, column)
                if c is None:
                    close = nearest(column, [c.storage for c in target.columns])
                    hint = '; did you mean `' + close[0] + '`?' if close else ''
                    raise Finding('E-NAM-001', 'no column `' + column + '` in `' + target.name + '`' + hint, at, {'name': column, 'candidates': close})
                if c.storage in names:
                    self.bad('E-EMB-002', 'column `' + c.storage + '` is assigned twice', at, construct='a column assigned twice')
                names.append(c.storage)
            self.resolve_all([e for _, _, e in st.targets])
        exprs = [rc.expr for rc in st.columns if not rc.star] + [ref.on for ref in st.tables] + [st.where] + st.group + [st.having]
        self.resolve_all([e for e in exprs if e is not None])
        for rc in st.columns:
            if rc.star and rc.qualifier:
                if not any(label.lower() == rc.qualifier.lower() for label, _ in self.scope):
                    labels = [label for label, _ in self.scope]
                    raise Finding('E-NAM-001', 'no table or alias `' + rc.qualifier + '` in this statement', rc.at,
                                  {'name': rc.qualifier, 'candidates': nearest(rc.qualifier, labels)})
        self.resolve_all(st.order, [rc for rc in st.columns if not rc.star])
        for e in [st.limit, st.offset]:
            if e is not None:
                saved, self.scope = self.scope, []
                self.resolve_all([e])
                self.scope = saved
        # types, clause by clause in source order
        self.grouped = bool(st.group)
        if st.kind == 'select':
            outputs, aggregate_query = self.outputs(st, 'result')
            aggregate_query = aggregate_query or bool(st.group)
            for ref in st.tables:
                if ref.on is not None:
                    self.need_bool(self.typed(ref.on, 'on'), '`ON`')
            if st.where is not None:
                self.need_bool(self.typed(st.where, 'where'), '`WHERE`')
            for g in st.group:
                x = self.typed(g, 'group')
                if self.pending(x):
                    self.default(x)
            if st.having is not None:
                self.need_bool(self.typed(st.having, 'having'), '`HAVING`')
                aggregate_query = True
            for o in st.order:
                x = self.typed(o, 'order')
                if self.pending(x):
                    self.default(x)
                aggregate_query = aggregate_query or x.aggregate
            for e in (st.limit, st.offset):
                if e is not None:
                    self.limit(e)
            if aggregate_query:
                self.check_grouping(st, outputs)
            return outputs
        if st.kind == 'insert':
            names = [self.column_of(target, column) for column, _ in st.targets]
            self.where = 'values'
            for row, close in st.rows:
                if len(row) != len(names):
                    self.bad('E-EMB-002', '`VALUES` gives ' + str(len(row)) + ' value' + ('' if len(row) == 1 else 's') + ' for ' + str(len(names)) + ' column' + ('' if len(names) == 1 else 's'),
                             row[0].at, construct='VALUES')
                for e, c in zip(row, names):
                    self.assign(e, c, target)
            missing = [c for c in target.columns if c not in names and not c.nullable and not c.default and not c.generated]
            if missing:
                c = missing[0]
                self.bad('E-EMB-004', '`INSERT` into `' + target.name + '` leaves out `' + c.storage + '`, which is not optional, has no default and is not a generated key',
                         st.tables[0].at, column=c.storage)
        if st.kind == 'update':
            self.where = 'set'
            for column, at, e in st.targets:
                c = self.column_of(target, column)
                if c.key:
                    raise Finding('E-DATA-007', '`SET` assigns the key `' + c.storage + '` of model ' + target.model + ': a model key is fixed when its row is made',
                                  at, {'model': target.model, 'entry': c.name, 'candidates': []})
                self.password(c, at)
                self.assign(e, c, target)
        if st.where is not None:
            self.need_bool(self.typed(st.where, 'where'), '`WHERE`')
        outputs, _ = self.outputs(st, 'returning')
        return outputs

    def outputs(self, st: Statement, where: str):
        """The result columns (or RETURNING's), typed: (label, type, nullable, column, expression) each."""
        outputs, aggregate = [], False
        for rc in st.columns:
            if rc.star:
                for label, ref in self.scope:
                    if rc.qualifier and label.lower() != rc.qualifier.lower():
                        continue
                    for c in ref.table.columns:
                        self.password(c, rc.at)
                        outputs.append((c.storage, c.type, c.nullable or ref.join == 'left', rc, Node('col', rc.at, name=c.storage, column=c, source=ref)))
            else:
                rc.typed = self.typed(rc.expr, where)
                if self.pending(rc.typed):
                    rc.typed = self.default(rc.typed)
                aggregate = aggregate or rc.typed.aggregate
                bare = self.bare(rc.expr)
                label = rc.alias or (bare.column.storage if bare.kind == 'col' and bare.column is not None else '')
                outputs.append((label, rc.typed.t, rc.typed.nullable, rc, rc.expr))
        return outputs, aggregate


    def limit(self, e: Node):
        self.where = 'limit'
        bare = self.bare(e)
        if bare.kind == 'hole':
            t, optional = self.hole(bare)
            want = INT(0)
            if optional or t.base != 'Int' or t.kind == 'enum':
                self.bad('E-EMB-004', '`LIMIT` and `OFFSET` take Int<0..>; found ' + describe(bare, self.holes), bare.at, expected='Int<0..>', found=show(t, optional))
            if not within(t.bounds(), want.bounds()):
                raise Finding('E-REF-001', describe(bare, self.holes) + ' is not proved within Int<0..>: narrow it first, `n as Int<0..> or fail`', bare.at,
                              {'required_range': 'Int<0..>', 'proved_interval': interval(t.bounds()), 'widening_point': ''},
                              'violated' if disjoint(t.bounds(), want.bounds()) else 'unproved')
            return
        x = self.infer(e)
        if self.pending(x):
            x = self.default(x)
        if x.t.base != 'Int' or x.t.kind == 'enum' or x.nullable:
            self.bad('E-EMB-004', '`LIMIT` and `OFFSET` take Int<0..>; found ' + describe(x.node, self.holes) + ' of type ' + show(x.t, x.nullable), x.node.at,
                     expected='Int<0..>', found=show(x.t, x.nullable))
        if bare.kind == 'lit' and bare.value < 0:
            raise Finding('E-REF-001', '`' + bare.name + '` is not within Int<0..>', bare.at,
                          {'required_range': 'Int<0..>', 'proved_interval': interval((bare.value, bare.value)), 'widening_point': ''}, 'violated')
        if bare.kind == 'unary' and bare.op == '-' and self.bare(bare.args[0]).kind == 'lit':
            inner = self.bare(bare.args[0])
            v = -inner.value
            if v < 0:
                raise Finding('E-REF-001', '`-' + inner.name + '` is not within Int<0..>', bare.at,
                              {'required_range': 'Int<0..>', 'proved_interval': interval((v, v)), 'widening_point': ''}, 'violated')

    def same_tree(self, a: Node, b: Node) -> bool:
        a, b = self.bare(a), self.bare(b)
        if a.kind != b.kind:
            return False
        if a.kind == 'col':
            return a.column is b.column and a.source is b.source and a.alias_of is b.alias_of
        if a.kind == 'case':
            return False
        if (a.op, a.value if a.kind in ('lit', 'bool', 'hole') else None, a.name, a.negated, a.distinct) != (b.op, b.value if b.kind in ('lit', 'bool', 'hole') else None, b.name, b.negated, b.distinct):
            return False
        return len(a.args) == len(b.args) and all(self.same_tree(x, y) for x, y in zip(a.args, b.args))

    def check_grouping(self, st: Statement, outputs):
        """Beside an aggregate or a GROUP BY, every column outside an aggregate stands inside a grouped expression."""
        def visit(node):
            if any(self.same_tree(node, g) for g in st.group):
                return
            node_ = self.bare(node)
            if node_.kind == 'call' and node_.name in AGGREGATES and (node_.name not in ('MIN', 'MAX') or len(node_.args) == 1):
                return
            if node_.kind == 'col':
                if node_.alias_of is not None:
                    return
                label = (node_.qualifier + '.' if node_.qualifier else '') + node_.name
                self.bad('E-EMB-002', 'column `' + label + '` stands outside an aggregate and outside `GROUP BY`: group by it, or aggregate it',
                         node_.value if node_.value is not None else node_.at, construct='ungrouped column')
            if node_.kind == 'case':
                base, arms, otherwise = node_.value
                for part in [base, otherwise] + [x for arm in arms for x in arm]:
                    if part is not None:
                        visit(part)
            for a in node_.args:
                visit(a)
        for label, t, nullable, rc, expr in outputs:
            if rc.star:
                if not any(self.same_tree(expr, g) for g in st.group):
                    self.bad('E-EMB-002', 'column `' + label + '` stands outside an aggregate and outside `GROUP BY`: group by it, or aggregate it', rc.at,
                             construct='ungrouped column')
            else:
                visit(expr)
        if st.having is not None:
            visit(st.having)
        for o in st.order:
            visit(o)


# ---- rows -----------------------------------------------------------------------------------------------------

def check_rows(outputs, expected: Expected, holes, scalar_ok):
    row = expected.row
    fields = []
    if row.kind == 'scalar':
        if len(outputs) != 1:
            raise Finding('E-EMB-004', 'a row of ' + row.name + ' takes one result column; this statement has ' + str(len(outputs)), outputs[1][3].at,
                          {'expected': row.name, 'found': str(len(outputs)) + ' columns'})
        label, t, nullable, rc, expr = outputs[0]
        fit(t, nullable, row.type, row.nullable, label, '', row.name, rc.at, holes)
        return fields
    if row.kind == 'other':
        raise Finding('E-EMB-004', 'a row type is a model, a class that derives Codec, or one column type; found ' + row.name, None,
                      {'expected': 'a model, a class that derives Codec, or a column type', 'found': row.name})
    by_label = {}
    for label, t, nullable, rc, expr in outputs:
        if label.lower() in by_label:
            raise Finding('E-EMB-004', 'two result columns are labelled `' + label + '`: give one an alias with `AS`', rc.at, {'column': label})
        by_label[label.lower()] = label
        match = [f for f in row.fields if f.name.lower() == label.lower() or storage_name(f.name).lower() == label.lower()]
        if not match:
            raise Finding('E-EMB-004', 'column `' + label + '` matches no field of ' + row.name, rc.alias_at if rc.alias else rc.at,
                          {'column': label, 'expected': row.name})
        f = match[0]
        fit(t, nullable, f.type, f.nullable, label, f.name, row.name, rc.alias_at if rc.alias else rc.at, holes)
        fields.append((label, f.name))
    matched = {f for _, f in fields}
    for f in row.fields:
        if f.name not in matched and not f.init:
            raise Finding('E-EMB-004', 'field `' + f.name + '` of ' + row.name + ' has no column: select `' + storage_name(f.name) + '`, or give the field an initialiser', None,
                          {'field': f.name, 'expected': row.name})
    return fields


def fit(t: SqlType, nullable: bool, want: SqlType, optional: bool, label, field_name, row, at, holes):
    """A column read into a field, as into a `let` of the field's type."""
    column = 'column `' + label + '`' if label else 'the result column'
    target = ('field `' + field_name + '` of ' + row) if field_name else 'the row type ' + row
    fields = {'field': field_name, 'column': label, 'expected': show(want, optional), 'found': show(t, nullable)}
    if not field_name:
        del fields['field']
    if nullable and not optional:
        raise Finding('E-EMB-004', column + ' may be NULL; ' + target + ' is not optional', at, fields)
    same = t.kind == want.kind and t.identity == want.identity
    if t.kind == 'plain' and want.kind == 'plain' and t.base == want.base == 'String':
        same = True
    if not same:
        raise Finding('E-EMB-004', column + ' of type ' + t.show() + ' does not fit ' + target + ', of type ' + show(want, optional), at, fields)
    if want.kind == 'plain' and not within(t.bounds(), want.bounds()):
        raise Finding('E-REF-001', column + ' of type ' + t.show() + ' is not proved within ' + target + ', of type ' + want.show() + ': declare it `' + want.ident + '`, or narrow the column',
                      at, {'required_range': want.show(), 'proved_interval': interval(t.bounds()), 'widening_point': ''},
                      'violated' if disjoint(t.bounds(), want.bounds()) else 'unproved')


# ---- the binding ----------------------------------------------------------------------------------------------

@dataclass
class Elaboration:
    kind: str                          # query, change, returning, rawquery, rawchange
    text: str                          # the statement with placeholders, without its header
    header: str
    params: list
    columns: list
    fields: list                       # (label, field)
    scalar: bool = False
    raw: bool = False
    types: list = field(default_factory=list)   # (label, SqlType, nullable) per result column, for the oracle

    @property
    def statement(self):
        return self.header + ' ' + self.text


def json_text(value) -> str:
    return json.dumps(value, separators=(',', ':'))


def header(dialect, params, columns, fields=None, hints=None, scalar=False, raw=False) -> str:
    parts = ['"dialect":' + json_text(dialect), '"params":' + json_text(params), '"columns":' + json_text(columns)]
    if fields is not None:
        parts.append('"fields":{' + ','.join(json_text(k) + ':' + json_text(v) for k, v in fields) + '}')
    if hints is not None:
        parts.append('"hints":{' + ','.join(json_text(k) + ':' + json_text(v) for k, v in hints) + '}')
    if scalar:
        parts.append('"scalar":true')
    if raw:
        parts.append('"raw":true')
    return '/*fortis.data {' + ','.join(parts) + '}*/'


def placeholders(segments, dialect: Dialect) -> str:
    out = []
    for i, seg in enumerate(segments):
        out.append(seg)
        if i < len(segments) - 1:
            out.append(dialect.placeholder(i))
    return ''.join(out)


def verify(tag: str, segments, holes, tables, expected: Expected) -> Elaboration:
    """Check one block (LR 16.3, the checker's rules 2 to 9) and give its statement, or raise the first Finding."""
    dialect = DIALECTS[tag]
    text, slots = slot_text(segments)
    hole_at = sorted(slots)
    # 2. holes: each a type a column may have
    for k, (t, optional) in enumerate(holes):
        if not admitted(t):
            raise Finding('E-EMB-004', 'a hole of type ' + show(t, optional) + ': a block hole takes an integer type, Float, Bool, String or StringView, a refinement or newtype of one, a payload-free enum, or one optional layer of these',
                          hole_at[k], {'found': show(t, optional)})
    # 3. mode
    raw = expected.kind in ('rawquery', 'rawchange')
    # 4. lex
    toks = lex(text, slots)
    params = [hint(t, optional) for t, optional in holes]
    if raw:
        return verify_raw(dialect, segments, toks, holes, expected, params)
    # 6. parse
    st = Parser(toks, dialect).statement()
    # 7, 8. names and types
    checker = Checker(dialect, holes, tables, expected)
    outputs = checker.run(st)
    # 9. the result
    kind = {'select': 'query'}.get(st.kind, 'returning' if st.returning else 'change')
    wanted = expected.kind
    names = {'query': 'Query[R]', 'change': 'Change', 'returning': 'ChangeReturning[R]'}
    if wanted == 'none' and kind != 'change':
        what = 'a SELECT block' if kind == 'query' else 'a block with RETURNING'
        raise Finding('E-EMB-004', what + ' needs its row type: annotate the binding, `let rows: ' + names[kind].replace('[R]', '[Row]') + ' = …`',
                      None, {'expected': names[kind]})
    if wanted not in ('none', kind):
        statement_name = {'select': 'a SELECT', 'insert': 'an INSERT', 'update': 'an UPDATE', 'delete': 'a DELETE'}[st.kind]
        if kind == 'returning':
            statement_name += ' with RETURNING'
        found = expected.show or wanted
        raise Finding('E-EMB-004', statement_name + ' block is ' + names[kind] + ', not ' + found, None, {'expected': names[kind], 'found': found})
    for label, t, nullable, rc, expr in outputs:
        bare = checker.bare(expr)
        if not rc.star and not rc.alias and bare.kind != 'col':
            if not (expected.row is not None and expected.row.kind == 'scalar' and len(outputs) == 1):
                raise Finding('E-EMB-002', 'a computed result column needs a label: write `AS name`', rc.at, {'construct': 'unlabelled column'})
    fields = None
    scalar = False
    if kind in ('query', 'returning'):
        fields = check_rows(outputs, expected, holes, True)
        scalar = expected.row.kind == 'scalar'
    columns = [hint(t, nullable) for label, t, nullable, rc, expr in outputs]
    text_out = placeholders(segments, dialect)
    return Elaboration(kind, text_out, header(dialect.tag, params, columns, None if scalar or fields is None else fields, scalar=scalar),
                       params, columns, fields or [], scalar, types=[(label, t, nullable) for label, t, nullable, rc, expr in outputs])


def verify_raw(dialect: Dialect, segments, toks, holes, expected: Expected, params) -> Elaboration:
    """A raw block: checked only as text (LR 16.3, "Raw blocks")."""
    words = [t for t in toks if t.kind != 'eof']
    if not words:
        raise Finding('E-EMB-002', 'a block needs one statement', toks[-1].start, {'construct': 'empty'})
    refused_first_word(words[0], dialect)
    for i, t in enumerate(words):
        if t.kind == 'param':
            raise Finding('E-EMB-002', 'a parameter written by hand (`' + t.text + '`): write `${value}`', t.start, {'construct': 'parameter'})
        if t.kind == 'op' and t.text == ';':
            semicolon(t)
        if t.kind == 'hole':
            before = words[i - 1] if i else None
            after = words[i + 1] if i + 1 < len(words) else None
            if (before is not None and ((before.kind == 'word' and before.upper in ('FROM', 'JOIN', 'INTO', 'UPDATE', 'TABLE', 'AS', 'INDEX', 'VIEW', 'TRIGGER'))
                                        or (before.kind == 'op' and before.text == '.'))) \
                    or (after is not None and after.kind == 'op' and after.text in ('.', '(')):
                raise Finding('E-EMB-003', 'a hole cannot stand where a name or keyword must', t.start, {})
    row = expected.row
    text = placeholders(segments, dialect)
    if expected.kind == 'rawchange':
        return Elaboration('rawchange', text, header(dialect.tag, params, [], raw=True), params, [], [], False, True)
    if row is None or row.kind == 'other':
        name = row.name if row is not None else '?'
        raise Finding('E-EMB-004', 'a row type is a model, a class that derives Codec, or one column type; found ' + name, None,
                      {'expected': 'a model, a class that derives Codec, or a column type', 'found': name})
    if row.kind == 'scalar':
        columns = [hint(row.type, row.nullable)]
        return Elaboration('rawquery', text, header(dialect.tag, params, columns, scalar=True, raw=True), params, columns, [], True, True)
    secret = next((f for f in row.fields if f.type.kind == 'password'), None)
    if secret is not None:
        raise Finding('E-EMB-004', 'field `' + secret.name + '` of ' + row.name + ' holds a PasswordHash: read and write it through its model', None,
                      {'field': secret.name, 'expected': row.name})
    fields, hints = [], []
    for f in row.fields:
        fields.append((f.name, f.name))
        if storage_name(f.name) != f.name:
            fields.append((storage_name(f.name), f.name))
        hints.append((f.name, hint(f.type, f.nullable)))
    return Elaboration('rawquery', text, header(dialect.tag, params, [], fields, hints, raw=True), params, [], fields, False, True)


# ---- shared-table entry point ---------------------------------------------------------------------------------

def expected_spelling(spec, schema):
    """A case's expected type: `Query[R]`, `ChangeReturning[R]`, `RawQuery[R]`, `Change`, `RawChange`, another
    type's name, or absent. R is a model, a row class of the schema, or a scalar type."""
    if spec is None:
        return None
    m = re.fullmatch(r'(Query|ChangeReturning|RawQuery)\[(.+)\]', spec)
    if m:
        r = m[2]
        if r in [t['model'] for t in schema['tables']]:
            row = {'kind': 'model', 'name': r}
        elif r in schema.get('rows', {}):
            row = {'kind': 'class', 'name': r, 'fields': schema['rows'][r]}
        else:
            t, _ = parse_type(r, schema.get('types', {}))
            row = {'kind': 'scalar', 'type': r} if admitted(t) else {'kind': 'other', 'name': r}
        return {'kind': {'Query': 'query', 'ChangeReturning': 'returning', 'RawQuery': 'rawquery'}[m[1]], 'show': spec, 'row': row}
    return {'kind': {'Change': 'change', 'RawChange': 'rawchange'}.get(spec, 'other'), 'show': spec}


def from_case(data, schemas):
    """Run one `tests/cases/data/blocks.json` input through the core; schemas from `block_schemas.json`."""
    schema = schemas[data['schema']]
    named = schema.get('types', {})
    tables = [table_from_json(t, named) for t in schema['tables']]
    holes = [parse_type(h, named) for h in data.get('holes', [])]
    expected = expected_from_json(expected_spelling(data.get('expected'), schema), named, tables)
    return verify(data.get('dialect', 'sqlite'), data['segments'], holes, tables, expected)


def case_outcome(data, schemas):
    """The `expect` object of a case: the statement, or the finding."""
    try:
        return {'statement': from_case(data, schemas).statement}
    except Finding as f:
        out = {'code': f.code, 'offset': f.offset, 'message': f.message, 'fields': f.fields}
        if f.status:
            out['status'] = f.status
        return out


# ---- the binding in the checker (LR 16.3; the checker's rules 1 to 10) ------------------------------------------

KIT = 'fortis.data'
BLOCK_TYPES = {'Query': 'query', 'ChangeReturning': 'returning', 'RawQuery': 'rawquery', 'Change': 'change', 'RawChange': 'rawchange'}
RULE = 'LANG-16-03'
SCALAR_NAMES = set(INTEGERS) | set(ALIASES) | {'Float', 'Bool', 'String', 'StringView'}
PRELUDE_NAMES = {'List', 'String', 'StringView', 'Outcome'}
SLOT = re.compile(r'fortisDataHole(\d+)')


def _strip(typ):
    from checker.types import LoanT
    from checker.literals import concrete
    while isinstance(typ, LoanT):
        typ = typ.inner
    return concrete(typ)


def sql_type(typer, typ):
    """A checker type as the binding sees it: (SqlType, optional)."""
    from checker.types import Refined, OptionalT, Named
    t = _strip(typ)
    optional = isinstance(t, OptionalT)
    if optional:
        t = _strip(t.inner)
        if isinstance(t, OptionalT):
            return SqlType(t.show() + '?', kind='unsupported'), True
    lo = hi = None
    if isinstance(t, Refined):
        lo, hi, t = t.lo, t.hi, t.base
    if not isinstance(t, Named) or t.args:
        return SqlType(t.show(), kind='unsupported'), optional
    if not t.package and t.origin in ('', 'fortis.prelude') and t.name in SCALAR_NAMES:
        name = ALIASES.get(t.name, t.name)
        base = 'Int' if name in INTEGERS else ('String' if name == 'StringView' else name)
        return SqlType(name, base, lo=lo, hi=hi, key='String' if name == 'StringView' else ''), optional
    d = typer.decl_of(t)
    if d is None:
        return SqlType(t.show(), kind='unsupported'), optional
    key = (d.package or '') + '/' + d.module + '.' + d.name
    if d.module == 'fortis.security' and d.name == 'PasswordHash':
        return SqlType(d.name, 'String', 'password', key=key), optional
    if d.kind == 'enum' and not d.type_params and d.variants and not any(d.variants.values()):
        return SqlType(d.name, 'String', 'enum', variants=tuple(d.variants), key=key), optional
    if d.kind == 'type' and d.alias is not None and not d.type_params:
        inner, inner_optional = sql_type(typer, d.alias)
        if inner_optional or inner.kind != 'plain':
            return SqlType(d.name, kind='unsupported', key=key), optional
        bounds = inner.bounds() if inner.base == 'Int' else (inner.lo, inner.hi)
        return SqlType(d.name, inner.base, 'nominal', bounds[0], bounds[1], key=key), optional
    return SqlType(d.name, kind='unsupported', key=key), optional


def visible_tables(typer):
    """The tables of the models this module declares or imports (the owner's decision of 9 December), with the
    checker's own field types, and each model's declaration."""
    import os
    from checker import models
    tables, decls = [], {}
    for m in models.visible_models(os.path.abspath(typer.dc.file)):
        d = typer.dc.table.get(m.name)
        if d is None or d.kind != 'class':
            continue
        columns = []
        for c in m.columns:
            if c.name not in d.fields:
                continue
            t, optional = sql_type(typer, d.fields[c.name][0])
            columns.append(Column(c.name, t, optional, c.key, c.generated, c.default is not None))
        tables.append(Table(m.table, d.name, columns))
        decls[id(d)] = tables[-1]
    return tables, decls


def row_of(typer, typ, decls):
    from checker.types import Named
    t = _strip(typ)
    st, optional = sql_type(typer, t)
    if admitted(st):
        return Row('scalar', show(st, optional), type=st, nullable=optional)
    d = typer.decl_of(t) if isinstance(t, Named) else None
    if d is not None and id(d) in decls:
        table = decls[id(d)]
        return Row('model', d.name, [Field(c.name, c.type, c.nullable, c.default) for c in table.columns])
    if d is not None and d.kind == 'class' and not d.type_params:
        visible = all(exported or d.module == typer.module for _, exported, _ in d.fields.values())
        if not visible or not typer.dc.implements(t, 'Decodable'):
            return Row('other', t.show())
        fields = []
        for name, (ft, _, has_default) in d.fields.items():
            ftype, optional = sql_type(typer, ft)
            fields.append(Field(name, ftype, optional, has_default))
        return Row('class', d.name, fields)
    return Row('other', t.show())


def expected_of(typer, expected, decls):
    from checker.types import Named
    if expected is None:
        return Expected('none'), None
    t = _strip(expected)
    d = typer.decl_of(t) if isinstance(t, Named) else None
    if d is not None and d.module == KIT and d.name in BLOCK_TYPES:
        kind = BLOCK_TYPES[d.name]
        if kind in ('query', 'returning', 'rawquery'):
            if not t.args:
                return Expected('other', t.show()), None
            return Expected(kind, t.show(), row_of(typer, t.args[0], decls)), t.args[0]
        return Expected(kind, t.show()), None
    return Expected('other', t.show()), None


def check_block(typer, node, token, env, expected):
    """A `sqlite` block in the Python checker: holes typed alone, then the core above; an accepted block elaborates
    into a call of the kit's constructor that only this binding's generated tokens may make (16.3)."""
    import copy as copy_mod
    from checker.types import Unknown
    saved = (typer.own.copy(), list(typer.in_flight), list(typer.handing),
             typer.facts.copy(), list(typer.carried), list(typer.temporary_borrows))
    drops = copy_mod.deepcopy(typer.drops)
    before = len(typer.records)
    result = _check_block(typer, node, token, env, expected)
    if isinstance(result, Unknown) or any(r['code'].startswith(('E-EMB-', 'E-NAM-001', 'E-REF-001', 'E-DATA-007')) for r in typer.records[before:]):
        (typer.own, typer.in_flight, typer.handing, typer.facts,
         typer.carried, typer.temporary_borrows) = saved
        if typer.drops is not None:
            typer.drops.clear()
            typer.drops.update(drops)
    return result


def block_positions(block, token):
    """The (line, column) of each scalar of the slot text: one slot per hole, then the end."""
    positions, cursor = [], 0
    mark = re.match(r'`+[a-z_][A-Za-z0-9_]*(\$*)', token.text)[1]
    mark_len = len(mark) or 1
    for k, seg in enumerate(block.segments):
        positions.extend(block.positions[cursor:cursor + len(seg)])
        cursor += len(seg)
        if k < len(block.holes):
            positions.append(block.positions[cursor])
            cursor += mark_len + 2 + len(block.holes[k][0])
    positions.append(block.positions[-1] if block.positions else (token.line, token.col))
    return positions


def _check_block(typer, node, token, env, expected):
    import copy as copy_mod
    import lexer
    from checker.types import Unknown, Named
    block = lexer.scan_block(token.text, line=token.line, col=token.col)
    tag = block.tag
    dialect = DIALECTS[tag]

    def record(code, message, line, col, fields, status=''):
        at = lexer.Token('BLOCK', token.text, line, col)
        if code.startswith('E-EMB-'):
            fields = {'binding': tag, 'context': tag + ' block', **fields}
        elif code == 'E-NAM-001':
            fields = {**fields, 'binding': tag}
        typer.rec(code, message, RULE, at, fields)
        if status:
            typer.records[-1]['status'] = status

    holes, expressions = [], []
    for k, (source, line, col) in enumerate(block.holes):
        try:
            expression = typer.dc.lib.rec.parse(typer.hole_tokens(token, k, source), 'expr')
        except Exception:
            typer.rec('E-SYN-013', 'a block hole must contain one complete Fortis expression', 'LANG-03-06',
                      lexer.Token('BLOCK', source, line, col), {'expected_tokens': ['one Fortis expression'], 'found_token': source})
            return Unknown('malformed block hole')
        effects_before = copy_mod.deepcopy(typer.eff)
        for effect in list(typer.eff.effects):
            typer.eff.remove(effect)
        typ = typer.infer(expression, env)
        bad = set(typer.eff.effects) & {'fail', 'suspend'}
        for effect in bad:
            typer.eff.remove(effect)
        typer.eff.imports(effects_before)
        typer.eff.sites.update(effects_before.sites)
        if bad:
            record('E-EMB-004', 'a block hole is infallible and non-suspending', line, col, {})
            return Unknown('fallible hole')
        holes.append(sql_type(typer, typ))
        expressions.append(expression)
    tables, decls = visible_tables(typer)
    wanted, row_type = expected_of(typer, expected, decls)
    try:
        elab = verify(tag, block.segments, holes, tables, wanted)
    except Finding as f:
        positions = block_positions(block, token)
        line, col = (token.line, token.col) if f.offset is None else positions[min(f.offset, len(positions) - 1)]
        record(f.code, f.message, line, col, f.fields, f.status)
        return Unknown('invalid SQL')
    if elab.kind in ('query', 'returning', 'rawquery'):
        result = Named(_kit_name(elab.kind), (row_type,), origin=KIT)
    else:
        result = Named(_kit_name(elab.kind), (), origin=KIT)
    text = elaboration_text(elab, holes, row_type, wanted.row)
    from checker import html
    import os
    import tree
    expansion = typer.dc.lib.rec.parse(lexer.lex(text), 'expr')
    for t in tree.tokens(expansion):
        _mark(t)
    for primary in tree.find_all(expansion, 'primaryExpr'):
        kids = primary[1]
        if len(kids) == 1 and isinstance(kids[0], lexer.Token) and kids[0].kind == 'LOWER' and SLOT.fullmatch(kids[0].text):
            old = kids[0]
            original = copy_mod.deepcopy(expressions[int(SLOT.fullmatch(old.text)[1])])
            kids[:] = [lexer.Token('PUNCT', '(', old.line, old.col), original, lexer.Token('PUNCT', ')', old.line, old.col)]
    _place(expansion, token)
    html.EXPANSIONS[(html.expansion_file(typer.dc.file), token.line, token.col, token.text)] = expansion
    typer.eff.add('alloc', 'proved', token)
    return result


def _kit_name(kind):
    return {'query': 'Query', 'change': 'Change', 'returning': 'ChangeReturning', 'rawquery': 'RawQuery', 'rawchange': 'RawChange'}[kind]


def _mark(token):
    import bindings
    origin = None
    if token.kind == 'UPPER':
        if token.text in BLOCK_TYPES:
            origin = KIT
        elif token.text in PRELUDE_NAMES:
            origin = 'fortis.prelude'
    bindings.mark(token, 'sqlite', origin)


def _place(expansion, token):
    """Generated tokens stand at the block's opening fence, so a run-time record names the block."""
    import tree
    for t in tree.tokens(expansion):
        if getattr(t, '_block_generated', None) == 'sqlite':
            t.line, t.col = token.line, token.col


def fortis_string(value: str) -> str:
    """A Fortis string literal (LR 3.5): its escapes, and `$` escaped so no interpolation starts."""
    escapes = {'"': '\\"', '\\': '\\\\', '\n': '\\n', '\r': '\\r', '\t': '\\t', '\0': '\\0', '$': '\\$'}
    return '"' + ''.join(escapes.get(c, c) for c in value) + '"'


def type_text(row: Row) -> str:
    """The spelling of a row type in generated code."""
    return row.name if row.kind != 'scalar' else show(row.type, row.nullable)


def scalar_spelling(t: SqlType) -> str:
    return t.show() if t.kind == 'plain' else t.ident


def encoder(k: int, t: SqlType, optional: bool) -> str:
    """A hole's canonical text, evaluated once (16.3: as the model members bind theirs)."""
    hole = 'fortisDataHole' + str(k)
    text = (lambda v: 'String.from(' + v + ').toText()') if t.ident == 'StringView' else (lambda v: '(' + v + ').toText()')
    if not optional:
        return text(hole)
    return '(match ' + hole + ' {\nnull => "null"\npresent(fortisDataValue) => ' + text('fortisDataValue') + '\n})'


def decoder(row: Row) -> str:
    """The decoder of one row: the row type's canonical decoder; for an optional scalar, `null` first."""
    if row.kind == 'scalar' and row.nullable:
        inner = scalar_spelling(row.type)
        outer = inner + '?'
        return ('pure fn(fortisDataText: StringView) Outcome[' + outer + '] => if fortisDataText == "null" {\n'
                'give Outcome[' + outer + '].success(null)\n} else {\ngive match ' + inner + '.fromText(fortisDataText) {\n'
                'success(fortisDataValue) => Outcome[' + outer + '].success(move fortisDataValue)\n'
                'failure(fortisDataFailure) => Outcome[' + outer + '].failure(move fortisDataFailure)\n}\n}')
    spelled = scalar_spelling(row.type) if row.kind == 'scalar' else row.name
    return 'pure fn(fortisDataText: StringView) Outcome[' + spelled + '] => ' + spelled + '.fromText(fortisDataText)'


def elaboration_text(elab: Elaboration, holes, row_type, row: Optional[Row]) -> str:
    """The core expression a block elaborates into (16.3): the kit's constructor with the statement, the holes'
    canonical texts in order and, for rows, the decoder; `fortisDataHole{k}` stands for each hole's expression."""
    params = 'List[String].of(' + ', '.join(encoder(k, t, o) for k, (t, o) in enumerate(holes)) + ')'
    name = _kit_name(elab.kind)
    fields = 'statement: ' + fortis_string(elab.statement) + ', params: ' + params
    if row is None:
        return name + '(' + fields + ')'
    spelled = row_type.show() if row.kind != 'scalar' else type_text(row)
    return name + '[' + spelled + '](' + fields + ', decode: ' + decoder(row) + ')'
