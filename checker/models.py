"""Data model validation and ordinary-source elaboration (Platform 5.1; X-973, X-974).

The Rust peer is fortis-di::models. SQL is a compile-time product; values travel only in bound parameters.
"""
from __future__ import annotations

import ast
import json
import math
from decimal import Decimal
import os
import re
from dataclasses import dataclass, field
from typing import Optional

from checker import heads
import lexer
import tree

RULE = "PLAT-05-01"
ALIAS = "fortisDataKit"
INTEGERS = {"Int", "Int8", "Int16", "Int32", "Int64", "UInt8", "UInt16", "UInt32", "UInt64"}
CANONICAL_CODEC = {"toText", "fromText", "toBytes", "fromBytes"}
GENERATED = CANONICAL_CODEC | {"find", "where", "create", "save", "delete", "createTable", "equals", "encode", "decode", "fortisDataDecode"}
MESSAGES = {
    "E-DATA-006": "where takes each named non-optional model column at most once (Platform 5.1)",
    "E-DATA-001": "a model needs exactly one table: naming an ASCII identifier without the sqlite_ prefix (Platform 5.1)",
    "E-DATA-002": "a model needs exactly one non-optional key of a supported column type (Platform 5.1)",
    "E-DATA-003": "a model column needs a supported scalar, nominal, refinement or payload-free enum, optionally nullable (Platform 5.2)",
    "E-DATA-004": "a model column default must be a constant of the column's type (Platform 5.1)",
    "E-DATA-005": "model column names must be distinct after storage-name conversion and methods must not replace generated members (Platform 5.1)",
}

class Constants(dict):
    """Constant initialisers retain explicit annotation types for model defaults."""
    def __init__(self, values=(), types=None):
        super().__init__(values)
        self.types = types or {}


@dataclass
class Column:
    name: str
    type_text: str
    key: bool
    token: object
    base: str = ""
    optional: bool = False
    nominal: bool = False
    enum_variants: list[str] = field(default_factory=list)
    default: Optional[str] = None
    default_value: object = None
    lo: Optional[int] = None
    hi: Optional[int] = None
    # the PostgreSQL integer type of an integer column's base type, never its refinement (Platform 5.2; X-1407)
    pg_integer: Optional[str] = None
    @property
    def storage(self):
        return snake(self.name)
    @property
    def hint(self):
        return ("String" if self.base == "PasswordHash" else self.base) + ("?" if self.optional else "")
    @property
    def generated(self):
        return self.key and self.nominal and self.base == "Int"

@dataclass
class Model:
    name: str
    table: str
    columns: list[Column]
    methods: list[str]
    node: object
    token: object
    exported: bool = True
    @property
    def key(self):
        return next(c for c in self.columns if c.key)


def snake(name):
    return ''.join(('_' if i and 'A' <= c <= 'Z' else '') + c.lower() if c.isascii() else c for i,c in enumerate(name))


def spelling(node):
    return ' '.join(t.text for t in tree.tokens(node) if t.kind not in ('NL', 'EOF'))


def parse(text):
    import parser as reference_parser
    try:
        return reference_parser.generated_module_parse(lexer.lex(text), 'module')    # the generated parser (D-2238)
    except Exception:
        return None


def problem(code, model, entry, token):
    return dict(code=code, message=MESSAGES[code], rule=RULE, line=token.line, column=token.col,
                fields=dict(model=model, entry=entry, candidates=[]))


def type_shape(text, defs, seen=(), consts=None):
    consts = consts if consts is not None else getattr(defs, 'constants', {})
    text = ''.join(text.split())
    optional = text.endswith('?')
    if optional:
        text = text[:-1]
        if text.endswith('?'):
            return None
    # Resolve nominal identity before builtin spelling, including shadowed names.
    if text in defs:
        kind, value = defs[text]
        if kind == 'resolved':
            if optional and value[1]: return None
            return value[0], optional or value[1], value[2], value[3], value[4], value[5], (value[6] if len(value) > 6 else None)
        if text in seen:
            return None
        if kind == 'type':
            inner = type_shape(value, defs, seen + (text,), consts)
            if inner is None or (optional and inner[1]):
                return None
            return inner[0], optional or inner[1], True, inner[3], inner[4], inner[5], inner[6]
        if kind == 'enum' and value:
            return 'String', optional, False, value, None, None, None
        return None
    refined = re.fullmatch(r'([^<>]+)<(?:(scalars):)?(.*?)(\.\.<|\.\.)(.*?)>', text)
    if refined:
        name, measure, lo, delimiter, hi = refined.groups()
        inner = type_shape(name, defs, seen, consts)
        if inner is None or inner[1] or inner[2] or inner[0] not in ('Int', 'String') or inner[3]:
            return None
        if (measure == 'scalars') != (inner[0] == 'String'):
            return None
        try:
            low = constant(lo, consts) if lo else None
            high = constant(hi, consts) if hi else None
            if delimiter == '..<':
                if high is None: return None
                high -= 1
            if any(value is not None and type(value) is not int for value in (low, high)):
                return None
        except (ValueError, SyntaxError, ArithmeticError):
            return None
        base_low = 0 if inner[0] == 'String' else inner[4]
        base_high = inner[5]
        if low is not None and base_low is not None and low < base_low:
            return None
        if high is not None and base_high is not None and high > base_high:
            return None
        low = low if low is not None else base_low
        high = high if high is not None else base_high
        if low is not None and high is not None and low > high:
            return None
        return inner[0], optional, inner[2], inner[3], low, high, inner[6]
    name = {'UInt': 'UInt64', 'Byte': 'UInt8'}.get(text, text)
    base = 'Int' if name in INTEGERS else name
    if base not in ('Int', 'Float', 'Bool', 'String'):
        return None
    low = high = None
    if name in INTEGERS:
        bits = int(re.search(r'\d+', name)[0]) if re.search(r'\d+', name) else 64
        unsigned = name.startswith('U')
        low, high = (0, (1 << bits)-1) if unsigned else (-(1 << (bits-1)), (1 << (bits-1))-1)
    return base, optional, False, [], low, high, pg_integer(name)


def pg_integer(name):
    """The PostgreSQL type of a column whose base type is the builtin `name`: smallint, integer or bigint for the
    integer types (Platform 5.2's PostgreSQL column; X-1407), None for the others."""
    if name in ('Int8', 'Int16', 'UInt8'): return 'smallint'
    if name in ('Int32', 'UInt16'): return 'integer'
    return 'bigint' if name in INTEGERS else None


def definitions(mt):
    defs, consts = {}, Constants()
    for d in tree.declarations(mt):
        if d['kind'] == 'type':
            defs[d['name']] = ('type', spelling(tree.find(d['node'], 'type')))
        elif d['kind'] == 'enum':
            if tree.child(d['node'], 'typeParams') is not None:
                defs[d['name']] = ('enum', [])
                continue
            variants = tree.find_all(d['node'], 'variant')
            # Variant payloads are never column representations.
            vals = []
            for v in variants:
                ts = tree.tokens(v)
                if any(t.text == '(' for t in ts):
                    vals = []; break
                vals.append(ts[0].text)
            defs[d['name']] = ('enum', vals)
        elif d['kind'] in ('class', 'interface', 'head'):
            defs[d['name']] = (d['kind'], None)
        elif d['kind'] == 'const':
            consts[d['name']] = spelling(tree.find(d['node'], 'constExpr'))
            annotation = tree.child(d['node'], 'type')
            if annotation is not None:
                consts.types[d['name']] = spelling(annotation)
    return defs, consts


def constant(text, consts, seen=()):
    compact = ''.join(text.split())
    if compact in consts:
        if compact in seen: raise ValueError('cyclic constant')
        return constant(consts[compact], consts, seen + (compact,))
    if compact == 'null': return None
    if compact in ('true', 'false'): return compact == 'true'
    # A scalar nominal's checked constant constructor preserves its representation.
    constructor_text = ''.join(t.text for t in lexer.lex(text) if t.kind not in ('NL', 'EOF'))
    m = re.fullmatch(r'(?:[A-Za-z_][\w]*\.)*[A-Z][\w]*\((.*)\)', constructor_text)
    if m:
        return constant(m[1], consts, seen)
    # Fortis escapes are deliberately smaller than Python's or JSON's (LR 3.5).
    # Translate each literal token before using Python's arithmetic AST.
    pieces = []
    for token in lexer.lex(text):
        if token.kind in ('NL', 'EOF'):
            continue
        if token.kind in ('STR', 'RAW'):
            if token.interps:
                raise ValueError('interpolation is not a constant')
            if token.kind == 'RAW':
                value = token.text[3:-3]
            else:
                value = re.sub(r'\\(.)', lambda m: {'n': '\n', 't': '\t', 'r': '\r', '0': '\0'}.get(m[1], m[1]), token.text[1:-1])
            pieces.append(repr(value))
        elif token.kind == 'INT':
            number = token.text.replace('_', '')
            pieces.append(str(int(number, 0) if number.lower().startswith(('0x', '0b', '0o')) else int(number)))
        else:
            pieces.append(token.text)
    expr = ast.parse(' '.join(pieces), mode='eval').body
    def ev(n):
        if isinstance(n, ast.Constant) and type(n.value) in (str, int, float, bool): return n.value
        if isinstance(n, ast.UnaryOp) and isinstance(n.op, ast.USub):
            value = ev(n.operand)
            if type(value) not in (int, float): raise ValueError('not a number')
            return -value
        if isinstance(n, ast.BinOp):
            a,b=ev(n.left),ev(n.right)
            if isinstance(n.op, ast.Add) and type(a) is str and type(b) is str: return a+b
            if type(a) not in (int, float) or type(b) not in (int, float):
                raise ValueError('arithmetic needs numbers')
            if isinstance(n.op, ast.Add): return a+b
            if isinstance(n.op, ast.Sub): return a-b
            if isinstance(n.op, ast.Mult): return a*b
            if isinstance(n.op, (ast.Div, ast.Mod)):
                if type(a) is int and type(b) is int:
                    quotient = (abs(a) // abs(b)) * (-1 if (a < 0) != (b < 0) else 1)
                    return quotient if isinstance(n.op, ast.Div) else a - quotient * b
                if isinstance(n.op, ast.Mod): raise ValueError('remainder needs integers')
                return a/b
        if isinstance(n, (ast.Name, ast.Attribute)):
            name = ast.unparse(n)
            if name in consts: return constant(name, consts, seen)
        raise ValueError('not a scalar constant')
    return ev(expr)


def checked_default_text(text, expected, consts, defs, seen=()):
    """Keep constructor identity until the default has been checked against its column."""
    compact = ''.join(text.split())
    if compact in consts:
        if compact in seen:
            raise ValueError('cyclic constant')
        declared = getattr(consts, 'types', {}).get(compact)
        if declared is not None:
            actual = type_shape(declared, defs, consts=consts)
            wanted = type_shape(expected, defs, consts=consts)
            if actual is None or wanted is None or actual[0] != wanted[0] or (actual[1] and not wanted[1]):
                raise ValueError('constant annotation has another type')
            if actual[2] or wanted[2] or actual[3] or wanted[3]:
                actual_name = ''.join(declared.split()).removesuffix('?')
                wanted_name = ''.join(expected.split()).removesuffix('?')
                identities = getattr(defs, 'identities', {})
                if identities.get(actual_name, actual_name) != identities.get(wanted_name, wanted_name):
                    raise ValueError('constant annotation has another nominal identity')
        return checked_default_text(consts[compact], expected, consts, defs, seen + (compact,))
    optional = ''.join(expected.split()).endswith('?')
    expected = ''.join(expected.split()).removesuffix('?')
    constructor_text = ''.join(t.text for t in lexer.lex(text) if t.kind not in ('NL', 'EOF'))
    constructor = re.fullmatch(r'((?:!?[A-Za-z_][\w]*\.)*[A-Z][\w]*)\((.*)\)', constructor_text)
    if constructor:
        name, argument = constructor.groups()
        identity = expected.split('<', 1)[0]
        identities = getattr(defs, 'identities', {})
        if identities.get(name, name) != identities.get(identity, identity):
            raise ValueError('default constructor has another type')
        definition = defs.get(identity)
        representation = definition[1] if definition and definition[0] == 'type' else identity
        if definition and definition[0] == 'resolved':
            imported_representation = getattr(defs, 'representations', {}).get(identity)
            if imported_representation is not None:
                return checked_default_text(argument, imported_representation, consts, defs, seen)
            shape = definition[1]
            representation = shape[0]
            if shape[3]: representation = identity
            if representation in defs:
                # A caller's shadow of a builtin cannot rebind this representation.
                if re.fullmatch(r'((?:[A-Za-z_][\w]*\.)*[A-Z][\w]*)\(.*\)', argument):
                    raise ValueError('nested constructor has another type')
                return argument
        return checked_default_text(argument, representation, consts, defs, seen)
    shape = type_shape(expected, defs, consts=consts)
    if shape is not None and shape[2] and not (compact == 'null' and optional):
        raise ValueError('nominal default needs its constructor')
    return text


def default_value(c, consts, defs):
    text = checked_default_text(c.default, c.type_text, consts, defs)
    if c.enum_variants:
        compact = ''.join(text.split())
        enum_name = ''.join(c.type_text.split()).removesuffix('?')
        visited = set()
        while enum_name in defs and defs[enum_name][0] == 'type':
            if enum_name in visited:
                raise ValueError('cyclic type')
            visited.add(enum_name)
            enum_name = ''.join(defs[enum_name][1].split()).removesuffix('?')
        qualifier, dot, variant = compact.rpartition('.')
        identities = getattr(defs, 'identities', {})
        same_enum = identities.get(qualifier, qualifier) == identities.get(enum_name, enum_name)
        if (not dot or same_enum) and variant in c.enum_variants:
            return variant
        if c.optional and compact == 'null': return None
        raise ValueError('not a variant of the column enum')
    value = constant(text, consts)
    if value is None:
        if c.optional: return value
        raise ValueError('required null')
    valid = {'Int': type(value) is int, 'Float': type(value) in (int,float),
             'Bool': type(value) is bool, 'String': type(value) is str, 'PasswordHash': False}[c.base]
    if not valid: raise ValueError('wrong scalar type')
    if c.base == 'Float' and type(value) is float and math.isnan(value):
        raise ValueError('NaN is not a column default')
    measured = len(value) if c.base == 'String' else value
    if c.base in ('Int','String') and ((c.lo is not None and measured < c.lo) or (c.hi is not None and measured > c.hi)):
        raise ValueError('outside refinement')
    return value


def analyse(text, extra_defs=None, extra_consts=None):
    mt = parse(text)
    if mt is None: return [], []
    defs, consts = definitions(mt)
    consts = Constants({**getattr(extra_defs,"constants",{}), **(extra_consts or {}), **consts},
                       {**getattr(extra_defs,"constant_types",{}), **getattr(extra_consts,"types",{}), **consts.types})
    if extra_defs: defs = extra_defs.merged(defs) if hasattr(extra_defs, 'merged') else {**extra_defs, **defs}
    models, probs = [], []
    for d in tree.declarations(mt):
        node = d['node']
        if d['kind'] != 'head' or not any(t.text == 'model' for t in tree.direct_tokens(node)): continue
        at = next(t for t in tree.direct_tokens(node) if t.text == 'model')
        # an aspect applies to a function or a method (11.8): above a model it applies to nothing, and an elaboration
        # that dropped it, or left it above the next declaration, would apply it to none or to the wrong one (D-3028)
        for use in d.get('aspects') or []:
            uts = tree.direct_tokens(use)
            shown = '@' + uts[1].text
            probs.append(dict(code='E-TYP-150', message=f"`{shown}` is written above a model, which no aspect applies to: an aspect applies to a function or a method (11.8); apply it to the model's methods it is meant for",
                              rule='LANG-11-09', line=uts[0].line, column=uts[0].col,
                              fields=dict(expected_type='a function or a method', actual_type='a model', primary_span=shown)))
        model = Model(d['name'], '', [], [], node, at)
        tables=[]; keys=[]; seen=set()
        for wrapper in tree.children(node):
            if tree.name(wrapper) != 'modelMember': continue
            member = next(c for c in tree.children(wrapper) if tree.is_node(c))
            kind=tree.name(member); ts=tree.tokens(member)
            if kind == 'modelTable':
                tables.append(ts[0])
                value = ts[-1].text[1:-1] if ts[-1].kind == 'STR' and not ts[-1].interps and '\\' not in ts[-1].text else ''
                if not re.fullmatch(r'[A-Za-z_][A-Za-z0-9_]*',value) or value.lower().startswith('sqlite_') or len(tables)>1:
                    probs.append(problem('E-DATA-001',model.name,'table',ts[0]))
                model.table=value
            elif kind in ('modelKey','fieldDecl'):
                iskey=kind=='modelKey'; nm=ts[1] if iskey else ts[0]
                tn=tree.find(member,'type'); dn=tree.child(member,'constExpr')
                c=Column(nm.text,spelling(tn),iskey,nm,default=spelling(dn) if dn else None)
                if iskey: keys.append(c)
                shape=type_shape(c.type_text,defs,consts=consts)
                if shape is None:
                    probs.append(problem('E-DATA-003',model.name,c.name,nm))
                else:
                    c.base,c.optional,c.nominal,c.enum_variants,c.lo,c.hi,c.pg_integer=shape
                    if iskey and c.optional: probs.append(problem('E-DATA-002',model.name,c.name,nm))
                    if c.default is not None:
                        try: c.default_value=default_value(c,consts,defs)
                        except (ValueError,TypeError,SyntaxError,ZeroDivisionError,OverflowError):
                            probs.append(problem('E-DATA-004',model.name,c.name,nm))
                if c.storage.lower() in seen or c.name in GENERATED or c.name.startswith('fortisData'):
                    probs.append(problem('E-DATA-005',model.name,c.name,nm))
                seen.add(c.storage.lower()); model.columns.append(c)
            elif kind == 'modelMethod':
                mh=tree.find(member,'methodHead'); mts=tree.tokens(mh)
                i=next(i for i,t in enumerate(mts) if t.text=='func'); nm=mts[i+1]
                # Canonical codec collisions are judged by the core with E-MIX-001 (6.10).
                if nm.text in GENERATED - CANONICAL_CODEC or nm.text.startswith('fortisData'):
                    probs.append(problem('E-DATA-005',model.name,nm.text,nm))
                model.methods.append(spelling(member))
        if not tables: probs.append(problem('E-DATA-001',model.name,'table',at))
        if len(keys)!=1: probs.append(problem('E-DATA-002',model.name,'key',keys[1].token if len(keys)>1 else at))
        models.append(model)
    return models,sorted(probs,key=lambda p:(p['line'],p['column'],p['code']))


def quote(s): return '"' + s.replace('"','""') + '"'
def sql_value(v):
    if v is None:return 'NULL'
    if type(v) is bool:return '1' if v else '0'
    if isinstance(v,str):
        if '\0' in v: return "(CAST(X'" + v.encode('utf-8').hex().upper() + "' AS TEXT))"
        return "'"+v.replace("'","''")+"'"
    if type(v) is float:
        if math.isinf(v): return '-1e999' if v < 0 else '1e999'
        if math.isnan(v): raise ValueError('NaN is not a column default')
        value = format(Decimal(str(v)), 'f')
        return value if '.' in value else value + '.0'
    return str(v)
def statement(sql,params=(),columns=()):
    return '/*fortis.data '+json.dumps(dict(params=list(params),columns=list(columns)),separators=(',',':'))+'*/ '+sql


def statements(m, where_fields=()):
    cs=m.columns; key=m.key; table=quote(m.table)
    projection=', '.join(quote(c.storage)+' AS '+quote(c.name) for c in cs)
    hints=[c.hint for c in cs]; kh=key.hint; k=quote(key.storage)
    selected=[c for c in cs if c.name in where_fields]
    predicate=(' WHERE '+ ' AND '.join(quote(c.storage)+' = ?' for c in selected)) if selected else ''
    params=[c.hint for c in selected]
    read='SELECT '+projection+' FROM '+table+predicate+' ORDER BY '+k
    insert=[c for c in cs if not c.generated]
    ins=(' ('+', '.join(quote(c.storage) for c in insert)+') VALUES ('+', '.join('?' for c in insert)+')') if insert else ' DEFAULT VALUES'
    cols=[]
    for c in cs:
        col=quote(c.storage)+' '+{'Int':'INTEGER','Bool':'INTEGER','Float':'REAL','String':'TEXT','PasswordHash':'TEXT'}[c.base]
        if not c.optional:col+=' NOT NULL'
        if c.key:col+=' PRIMARY KEY'
        values=[0,1] if c.base=='Bool' else c.enum_variants
        if values:col+=' CHECK ('+quote(c.storage)+' IN ('+', '.join(sql_value(v) for v in values)+'))'
        if c.default is not None:col+=' DEFAULT '+sql_value(c.default_value)
        cols.append(col)
    saved=[c for c in cs if not c.key]
    assignments=', '.join(quote(c.storage)+' = ?' for c in saved) or k+' = '+k
    return {
        'createTable':statement('CREATE TABLE IF NOT EXISTS '+table+' ('+', '.join(cols)+') STRICT'),
        'find':statement('SELECT '+projection+' FROM '+table+' WHERE '+k+' = ? ORDER BY '+k+' LIMIT 1',[kh],hints),
        'create':statement('INSERT INTO '+table+ins+' RETURNING '+projection,[c.hint for c in insert],hints),
        'save':statement('UPDATE '+table+' SET '+assignments+' WHERE '+k+' = ?',[c.hint for c in saved]+[kh]),
        'delete':statement('DELETE FROM '+table+' WHERE '+k+' = ?',[kh]),
        'all':statement(read+' LIMIT ?',params+['Int'],hints),
        'first':statement(read+' LIMIT CASE WHEN ? < 0 THEN 1 ELSE min(?, 1) END',params+['Int','Int'],hints),
        'count':statement('SELECT COUNT(*) AS "count" FROM (SELECT '+k+' FROM '+table+predicate+' ORDER BY '+k+' LIMIT ?)',params+['Int'],['Int']),
    }


PG_NAME_BYTES = 63


def pg_value(v):
    """A constant default as a PostgreSQL literal (Platform 5.2). PostgreSQL text holds no U+0000: such a default is
    written with an escape PostgreSQL refuses when the table is made."""
    if v is None: return 'NULL'
    if type(v) is bool: return 'TRUE' if v else 'FALSE'
    if isinstance(v, str):
        if '\0' in v:
            return "E'" + v.replace('\\', '\\\\').replace("'", "\\'").replace('\0', '\\x00') + "'"
        return "'" + v.replace("'", "''") + "'"
    if type(v) is float and math.isinf(v): return "'-Infinity'" if v < 0 else "'Infinity'"
    return sql_value(v)


def pg_type(c):
    if c.base == 'Int': return c.pg_integer or 'bigint'
    return {'Float': 'double precision', 'Bool': 'boolean', 'String': 'text COLLATE "C"', 'PasswordHash': 'text COLLATE "C"'}[c.base]


def postgres_statements(m, where_fields=()):
    """The same members' statements for PostgreSQL (Platform 5.2; X-1407): `$n` placeholders, PostgreSQL's column
    types without STRICT, a generated integer key as an identity column, a limit that is null when negative, the
    count's subquery named, and a String key ordered by code point. A model with a name PostgreSQL would truncate
    (more than 63 bytes) has an empty text for every member, which the runtime refuses on PostgreSQL alone."""
    cs = m.columns
    names = [m.table] + [c.storage for c in cs] + [c.name for c in cs]
    if any(len(n.encode('utf-8')) > PG_NAME_BYTES for n in names):
        return {member: '' for member in statements(m, where_fields)}
    key = m.key; table = quote(m.table)
    projection = ', '.join(quote(c.storage)+' AS '+quote(c.name) for c in cs)
    hints = [c.hint for c in cs]; kh = key.hint; k = quote(key.storage)
    order = ' ORDER BY '+k+(' COLLATE "C"' if key.base in ('String', 'PasswordHash') else '')
    selected = [c for c in cs if c.name in where_fields]
    predicate = (' WHERE '+' AND '.join(quote(c.storage)+' = $'+str(i) for i, c in enumerate(selected, 1))) if selected else ''
    params = [c.hint for c in selected]
    n = len(selected) + 1
    read = 'SELECT '+projection+' FROM '+table+predicate+order
    limit = ' LIMIT CASE WHEN $'+str(n)+' < 0 THEN NULL ELSE $'+str(n)+' END'
    insert = [c for c in cs if not c.generated]
    ins = (' ('+', '.join(quote(c.storage) for c in insert)+') VALUES ('+', '.join('$'+str(i) for i in range(1, len(insert)+1))+')') if insert else ' DEFAULT VALUES'
    cols = []
    for c in cs:
        col = quote(c.storage)+' '+pg_type(c)
        if c.generated and c.default is None:
            col += ' GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY'
        else:
            if not c.optional: col += ' NOT NULL'
            if c.key: col += ' PRIMARY KEY'
        if c.enum_variants: col += ' CHECK ('+quote(c.storage)+' IN ('+', '.join(pg_value(v) for v in c.enum_variants)+'))'
        if c.default is not None: col += ' DEFAULT '+pg_value(c.default_value)
        cols.append(col)
    saved = [c for c in cs if not c.key]
    assignments = ', '.join(quote(c.storage)+' = $'+str(i) for i, c in enumerate(saved, 1)) or k+' = '+k
    return {
        'createTable': statement('CREATE TABLE IF NOT EXISTS '+table+' ('+', '.join(cols)+')'),
        'find': statement('SELECT '+projection+' FROM '+table+' WHERE '+k+' = $1'+order+' LIMIT 1', [kh], hints),
        'create': statement('INSERT INTO '+table+ins+' RETURNING '+projection, [c.hint for c in insert], hints),
        'save': statement('UPDATE '+table+' SET '+assignments+' WHERE '+k+' = $'+str(len(saved)+1), [c.hint for c in saved]+[kh]),
        'delete': statement('DELETE FROM '+table+' WHERE '+k+' = $1', [kh]),
        'all': statement(read+limit, params+['Int'], hints),
        'first': statement(read+' LIMIT CASE WHEN $'+str(n)+' < 0 THEN 1 ELSE LEAST($'+str(n+1)+', 1) END', params+['Int', 'Int'], hints),
        'count': statement('SELECT COUNT(*) AS "count" FROM (SELECT '+k+' FROM '+table+predicate+order+limit+') AS "rows"', params+['Int'], ['Int']),
    }


def source_slice(text, node):
    ts=tree.tokens(node); ls=text.split('\n')
    offsets=[0]
    for line in ls: offsets.append(offsets[-1]+len(line)+1)
    return text[offsets[ts[0].line-1]+ts[0].col-1:offsets[ts[-1].line-1]+ts[-1].col-1+len(ts[-1].text)]


def combination(fields): return '_'.join(str(i) for i in fields) if fields else 'None'
def where_method(fields): return 'fortisDataWhere'+combination(fields)
def query_class(model,fields): return 'FortisData'+model+'Query'+combination(fields)


def where_calls(text,models):
    mt=parse(text); calls=[]; probs=[]
    if mt is None:return calls,probs
    by_name={m.name:m for m in models}
    for node in tree.find_all(mt,'primaryExpr'):
        tr=tree.child(node,'typeRef'); member=tree.child(node,'memberName'); args=tree.child(node,'argList')
        if tr is None or member is None or not any(t.text == '(' for t in tree.direct_tokens(node)):continue
        nm=''.join(t.text for t in tree.tokens(tr)); tok=tree.tokens(member)[0]
        if nm not in by_name or tok.text!='where':continue
        model=by_name[nm]; names=[]; valid=True
        for arg in tree.children(args) if args is not None else []:
            if tree.name(arg)!='arg':continue
            direct=tree.direct_tokens(arg)
            if len(direct)<2 or direct[1].text!=':':valid=False;continue
            names.append(direct[0].text)
        cols={c.name:i for i,c in enumerate(model.columns) if not c.optional}
        if len(set(names))!=len(names) or any(n not in cols for n in names):valid=False
        if not valid:
            probs.append(problem('E-DATA-006',model.name,'where',tok));continue
        fields=tuple(sorted(cols[n] for n in names))
        calls.append((model.name,fields,tok))
    return calls,probs


def ft_string(s):
    # Fortis has four control escapes; JSON's \b, \f and \u forms are not Fortis escapes.
    escapes = {'"': '\\"', '\\': '\\\\', '\n': '\\n', '\r': '\\r', '\t': '\\t', '\0': '\\0'}
    return '"' + ''.join(escapes.get(ch, ch) for ch in s).replace('${', '\\${') + '"'


def generated_class(m, combinations, kit=ALIAS, helper=None):
    name=m.name; cs=m.columns; key=m.key
    helper=helper or "FortisData"+name
    prelude=kit+"Prelude"
    ctype=helper+"ConnectionType"
    sql=statements(m); pg=postgres_statements(m); bound=f'where {ctype} implements {kit}.Connection'
    q=lambda s:ft_string(s)
    # one statement per engine: the connection's engine chooses (X-1407)
    both=lambda member,sqlite=sql,postgres=pg:q(sqlite[member])+', '+q(postgres[member])
    def values(columns,prefix=''):
        return f'{prelude}.List[{prelude}.String].of('+', '.join(name+'.fortisDataParam'+str(cs.index(c))+'('+prefix+c.name+')' for c in columns)+')'
    bad=lambda column:f'{kit}.BadRow(column: {q(column)}, message: "stored column does not decode")'
    out=[f'export class {name} derive {prelude}.Codec implements {prelude}.Equatable {{']
    out += [f'  export {c.name}: {c.type_text}'+(' = '+c.default if c.default is not None else '') for c in cs]
    method_indices = set(range(len(out), len(out) + len(m.methods)))
    out += ['  '+method for method in m.methods]
    comparisons=' && '.join(f'{name}.fortisDataParam{i}(self.{c.name}) == {name}.fortisDataParam{i}(other.{c.name})' for i,c in enumerate(cs))
    out += [f'  export pure func equals(self, other: {name}) {prelude}.Bool => {comparisons}']
    for i,c in enumerate(cs):
        for suffix,typ in [('Param',c.type_text),('RawParam',prelude+'.'+c.hint)]:
            out += [f'  pure func fortisData{suffix}{i}(fortisDataValue: {typ}) {prelude}.String {{']
            if c.optional and (suffix == 'RawParam' or c.type_text.rstrip().endswith('?')):
                out += ['    if fortisDataValue == null { return "null" }']
            out += ['    return fortisDataValue.toText()', '  }']
    out += [f'  export try func createTable[{ctype}](fortisDataConnection: editable {ctype}) {bound} {{',
            f'    discard {kit}.execute(editable fortisDataConnection, {both("createTable")}, {prelude}.List[{prelude}.String].of()) or fail', '  }']
    out += [f'  export try func find[{ctype}](fortisDataConnection: {ctype}, key: {key.type_text}) {name}? {bound} {{',
            f'    let fortisDataRows = {kit}.query(fortisDataConnection, {both("find")}, {prelude}.List[{prelude}.String].of({name}.fortisDataParam{cs.index(key)}(key))) or fail',
            '    if fortisDataRows.isEmpty() { return null }',
            f'    let fortisDataRow = fortisDataRows.at(0) or fail {bad(key.name)}',
            f'    return {name}.fortisDataDecode(fortisDataRow) or fail', '  }']
    insert=[c for c in cs if not c.generated]
    params=', '.join(c.name+': '+c.type_text+(' = '+c.default if c.default is not None else '') for c in insert)
    out += [f'  export try func create[{ctype}](fortisDataConnection: editable {ctype}'+(', '+params if params else '')+f') {name} {bound} {{',
            f'    let fortisDataRows = {kit}.query(fortisDataConnection, {both("create")}, {values(insert)}) or fail',
            f'    let fortisDataRow = fortisDataRows.at(0) or fail {bad(key.name)}',
            f'    return {name}.fortisDataDecode(fortisDataRow) or fail', '  }']
    saved=[c for c in cs if not c.key]
    conflict=f'    if fortisDataChanged != 1 {{ fail {kit}.Conflict(message: "no row with this key") }}'
    out += [f'  export try func save[{ctype}](self, fortisDataConnection: editable {ctype}) {bound} {{',
            f'    let fortisDataChanged = {kit}.execute(editable fortisDataConnection, {both("save")}, {values(saved+[key],"self.")}) or fail', conflict, '  }',
            f'  export try func delete[{ctype}](owned self, fortisDataConnection: editable {ctype}) {bound} {{',
            f'    let fortisDataChanged = {kit}.execute(editable fortisDataConnection, {both("delete")}, {values([key],"self.")}) or fail', conflict, '  }']
    for fields in sorted(combinations):
        cols=[cs[i] for i in fields]; qc=helper+"Query"+combination(fields)
        ps=', '.join(c.name+': '+c.type_text for c in cols)
        out += [f'  export pure func {where_method(fields)}({ps}) {qc} => {qc}(params: {values(cols)}, cap: -1)']
    out += [f'  try func fortisDataDecode(fortisDataText: {prelude}.StringView) {name} {{',
            f'    let fortisDataRaw = {helper}Row.fromText(fortisDataText) or fail {bad(key.name)}']
    for i,c in enumerate(cs):
        payload=q('{'+json.dumps(c.name)+':')[:-1]+'${'+name+'.fortisDataRawParam'+str(i)+'(fortisDataRaw.'+c.name+')}'+q('}')[1:]
        out += [f'    discard {helper}Column{i}.fromText({payload}) or fail {bad(c.name)}']
    out += [f'    return {name}.fromText(fortisDataText) or fail {bad(key.name)}','  }','}']
    out += [f'class {helper}Row derive {prelude}.Codec {{']+[f'  export {c.name}: {prelude}.{c.hint}' for c in cs]+['}']
    for i,c in enumerate(cs):
        out += [f'class {helper}Column{i} derive {prelude}.Codec {{',f'  export {c.name}: {c.type_text}','}']
    out += [f'class {helper}Count derive {prelude}.Codec {{',f'  export count: {prelude}.Int','}']
    for fields in sorted(combinations):
        qc=helper+"Query"+combination(fields); sq=statements(m,[cs[i].name for i in fields]); pq=postgres_statements(m,[cs[i].name for i in fields])
        out += [f'export class {qc} {{',f'  params: {prelude}.List[{prelude}.String]',f'  cap: {prelude}.Int',
                f'  export pure func limit(self, n: {prelude}.Int<0..>) {qc} => {qc}(params: copy self.params, cap: n)']
        for member,ret in [('all',f'{prelude}.List[{name}]'),('first',name+'?'),('count',prelude+'.Int')]:
            extras=f'{prelude}.List[{prelude}.String].of(self.cap.toText()'+(', self.cap.toText()' if member=='first' else '')+')'
            out += [f'  export try func {member}[{ctype}](self, fortisDataConnection: {ctype}) {ret} {bound} {{',
                    f'    let fortisDataParams = self.params.concat({extras})',
                    f'    let fortisDataRows = {kit}.query(fortisDataConnection, {both(member,sq,pq)}, fortisDataParams) or fail']
            if member=='all':
                out += [f'    let mut fortisDataResult = {prelude}.List[{name}].of()', '    for fortisDataRow in fortisDataRows {',
                        f'      let fortisDataItem = {name}.fortisDataDecode(fortisDataRow) or fail',
                        '      fortisDataResult.push(move fortisDataItem)','    }','    return move fortisDataResult']
            elif member=='first':
                out += ['    if fortisDataRows.isEmpty() { return null }',f'    let fortisDataRow = fortisDataRows.at(0) or fail {bad(key.name)}',f'    return {name}.fortisDataDecode(fortisDataRow) or fail']
            else:
                out += [f'    let fortisDataRow = fortisDataRows.at(0) or fail {bad("count")}',
                        f'    let fortisDataItem = {helper}Count.fromText(fortisDataRow) or fail {bad("count")}',
                        '    return fortisDataItem.count']
            out += ['  }']
        out += ['}']
    # Replace a failed codec outcome by a declared BadRow while consuming its Failure.
    out = [re.sub(rf' or fail ({kit}\.BadRow\(.*\))$', r' catch fortisDataCaught { report fortisDataCaught\n      fail \1 }', line) for line in out]
    flat=[]; trusted=set(); authored=set()
    for i,line in enumerate(out):
        if i not in method_indices and (f'{kit}.query(fortisDataConnection,' in line or f'{kit}.execute(editable fortisDataConnection,' in line):
            trusted.add(len(flat))
        parts=line.split('\n')
        if i in method_indices: authored.update(range(len(flat),len(flat)+len(parts)))
        flat.extend(parts)
    return flat, trusted, authored


# Intrinsic access is attached to generated token positions, never a user-spellable name or comment.
_INTRINSICS={}
_GENERATED_TOKENS={}
_CODEC_LINES={}
_MODEL_KEYS={}

def codec_enum(dc, typ, home=None, seen=()):
    from checker.types import OptionalT, Refined
    if isinstance(typ, OptionalT): return codec_enum(dc,typ.inner,home,seen)
    if isinstance(typ, Refined): return codec_enum(dc,typ.base,home,seen)
    d=dc.resolve_type(typ,home)
    if d is None or (d.module,d.name) in seen:return False
    if d.kind == "enum":return bool(d.variants) and not d.type_params and not any(d.variants.values())
    if d.kind == "type" and d.alias is not None:
        return codec_enum(dc,d.alias,dc._next_home(d,home),seen+((d.module,d.name),))
    return False

_VISIBLE={}
SQL_BLOCK=re.compile(r'`{3,}(?:sqlite|postgres)\b')


def visible_models(path):
    """The models a module's SQL blocks may name: those it declares or imports (LR 16.3)."""
    return _VISIBLE.get(path, [])


def model_key(file, tok, model):
    return _MODEL_KEYS.get(os.path.abspath(file), {}).get((tok.line, model))


def generated_line_allowed(file, tok):
    return tok.line in _CODEC_LINES.get(os.path.abspath(file), set())


def codec_allowed(dc, tok, typ):
    import bindings
    if bindings.generated(tok) == 'sqlite':
        return codec_enum(dc, typ)
    if not generated_line_allowed(dc.file, tok): return False
    if codec_enum(dc, typ): return True
    # a generated row or column class, whose fields the data kit's codec reads by name: each one encodable or a codec
    # enum (D-3066's field walk judges declared codecs; the kit's are judged here)
    from checker.types import Named
    d = dc.resolve_type(typ) if isinstance(typ, Named) else None
    if d is not None and d.kind == "class" and d.fields and all(codec_enum(dc, f) or (dc.implements(f, "Encodable") and dc.implements(f, "Decodable")) for f, _, _ in d.fields.values()):
        return True
    # A password's storage codec is confined to authenticated emitted source. The
    # declaration still fails ordinary Encodable/Decodable eligibility, recursively.
    forbidden = dc.off_the_wire(typ)
    d = dc.resolve_type(forbidden) if forbidden is not None else None
    return d is not None and d.module == 'fortis.security' and d.name == 'PasswordHash' and not d.type_identity


def validate_intrinsic_tree(file, mtree):
    path=os.path.abspath(file)
    if path not in _INTRINSICS: return
    actual=tuple((t.kind,t.text,t.line,t.col) for t in tree.tokens(mtree) if t.kind != "EOF")
    if actual not in _GENERATED_TOKENS.get(path, set()):
        _INTRINSICS.pop(path,None)
        _CODEC_LINES.pop(path,None)
        _MODEL_KEYS.pop(path,None)


def intrinsic_allowed(file, tok, path, member):
    return path=='fortis.data' and member in ('execute','query') and (tok.line,tok.col,member) in _INTRINSICS.get(os.path.abspath(file),set())


def elaborate(text, file='model.ft'):
    path=os.path.abspath(file)
    # Every input is a fresh source activation, including a copied prior expansion.
    _INTRINSICS.pop(path, None)
    _CODEC_LINES.pop(path, None)
    _MODEL_KEYS.pop(path, None)
    _GENERATED_TOKENS.pop(path, None)
    extra_defs={}; visible=[]; package_combos={}
    _VISIBLE.pop(path, None)
    if 'model' in text or re.search(r'\.\s*where\s*\(',text) or SQL_BLOCK.search(text):
        from checker.model_sources import package_context
        extra_defs,visible,package_combos=package_context(text,file)
    models,probs=analyse(text,extra_defs)
    if SQL_BLOCK.search(text):
        # the models a `sqlite` block of this module sees: declared here or imported by name (16.3; X-1406)
        _VISIBLE[path]=list(visible or models)
    calls,callprobs=where_calls(text,visible or models) if not probs else ([],[])
    probs+=callprobs
    lines=text.split('\n')
    if (not models and not calls) or probs:
        return heads.Elaborated(text,None,len(lines),probs,models)
    # Remove model declarations, preserving every source line; generated declarations follow the module.
    edits=[]
    method_origins={}
    offsets=[0]
    for line in text.split('\n'):offsets.append(offsets[-1]+len(line)+1)
    def pos(t):return offsets[t.line-1]+t.col-1
    for m in models:
        start=pos(m.token); ts=tree.tokens(m.node); end=pos(ts[-1])+len(ts[-1].text)
        # export belongs to the enclosing declaration, outside headBlock.
        prefix=text[offsets[m.token.line-1]:start]
        if prefix.strip()=='export':start=offsets[m.token.line-1]
        edits.append((start,end,''.join('\n' if ch=='\n' else ' ' for ch in text[start:end])))
        m.methods=[]
        method_origins[m.name]=[]
        for member in tree.children(m.node):
            method=tree.find(member,'modelMethod') if tree.name(member)=='modelMember' else None
            if method is None:continue
            ts=tree.tokens(method); method_start=pos(ts[0]); method_end=pos(ts[-1])+len(ts[-1].text)
            copied=text[method_start:method_end]
            for _,fields,tok in sorted(calls,key=lambda call:pos(call[2]),reverse=True):
                if method_start <= pos(tok) < method_end:
                    at=pos(tok)-method_start
                    copied=copied[:at]+where_method(fields)+copied[at+len(tok.text):]
            m.methods.append(copied)
            method_origins[m.name].extend(range(ts[0].line, ts[-1].line + 1))
    for _,fields,tok in calls:
        if not any(start <= pos(tok) < end for start,end,_ in edits):
            edits.append((pos(tok),pos(tok)+len(tok.text),where_method(fields)))
    changed=text
    for start,end,replacement in sorted(edits,reverse=True):changed=changed[:start]+replacement+changed[end:]
    used={t.text for t in lexer.lex(text) if t.kind in ('LOWER','UPPER')}
    kit=ALIAS
    index=0
    while kit in used or kit+"Prelude" in used:
        index+=1;kit=ALIAS+str(index)
    prefix=f'import fortis.data as {kit}\nimport fortis.prelude as {kit}Prelude\n' if models else ''
    out=prefix+changed
    origins=([models[0].token.line]*2 if models else [])+list(range(1,len(lines)+1)); source_lines=len(origins)
    generated=[]; allowed_lines=set(); codec_lines=set(); model_keys={}
    for m in models:
        combos={fields for nm,fields,_ in calls if nm==m.name} | package_combos.get(m.name,set())
        helper='FortisData'+m.name
        suffix=0
        while any(word.startswith(helper) for word in used):
            suffix+=1;helper='FortisData'+m.name+str(suffix)
        model_keys[(source_lines+1+len(generated), m.name)] = m.key.name
        gen,trusted,authored=generated_class(m,combos,kit,helper)
        used.update(t.text for t in lexer.lex('\n'.join(gen)) if t.kind in ('LOWER','UPPER'))
        codec_lines.update(source_lines+1+len(generated)+n for n in range(len(gen)) if n not in authored)
        allowed_lines.update(source_lines + 1 + len(generated) + n for n in trusted)
        generated_origins=[m.token.line]*len(gen)
        for line,origin in zip(sorted(authored),method_origins[m.name]):
            generated_origins[line]=origin
        generated+=gen;origins += generated_origins
    if generated:out+='\n'+'\n'.join(generated)
    allowed=set()
    for t in lexer.lex(out):
        if t.line in allowed_lines and t.text in ('execute','query'):allowed.add((t.line,t.col,t.text))
    _INTRINSICS[path]=allowed
    _CODEC_LINES[path]=codec_lines
    _MODEL_KEYS[path]=model_keys
    # the tokens the checker reads, a list literal's call and its alias import included (X-1379; D-2531)
    read=parse(out)
    full=tuple((t.kind,t.text,t.line,t.col) for t in (tree.tokens(read) if read is not None else lexer.lex(out)) if t.kind != "EOF")
    # run/build remove only tests before checking. Authorise exactly that projection too,
    # rather than relaxing the fingerprint to a subset of token locations.
    from project import program_tree
    projected=program_tree(read)
    production=tuple((t.kind,t.text,t.line,t.col) for t in tree.tokens(projected) if t.kind != "EOF")
    _GENERATED_TOKENS[path]={full, production}
    return heads.Elaborated(out,origins,source_lines,[],models)
