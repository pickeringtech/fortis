"""The v0.4 HTML binding: closed, insertion-stable trees and core expression elaboration.

The verifier never substitutes a hole into HTML source. Hole slots are distinct tokens;
only a verified fragment or the kit's CSRF markup may bypass scalar escaping.
"""
from __future__ import annotations

from dataclasses import dataclass, field
import html as html_std
import re

CATEGORIES = {'Phrasing', 'Flow', 'Body', 'Items', 'Rows'}
PHRASING = set('a abbr b bdi bdo br button cite code data del dfn em i img input ins kbd label mark meter output progress q s samp select small span strong sub sup textarea time u var wbr'.split())
FLOW = PHRASING | set('address article aside blockquote details div dl fieldset figure footer h1 h2 h3 h4 h5 h6 header hr main nav ol p pre listing section table ul'.split())
ELEMENTS = FLOW | set('form li dt dd figcaption caption col colgroup tbody thead tfoot tr td th option optgroup legend summary'.split())
VOID = {'br', 'hr', 'img', 'input', 'wbr', 'col'}
PHRASING_PARENTS = PHRASING - VOID - {'select', 'textarea'} | set('p h1 h2 h3 h4 h5 h6 pre listing dt legend summary caption'.split())
FLOW_PARENTS = set('address article aside blockquote details div dd fieldset figure figcaption footer header main nav section li td th form'.split())
SPECIAL_CHILDREN = {'ul': {'li'}, 'ol': {'li'}, 'dl': {'dt', 'dd'}, 'table': {'caption', 'colgroup', 'thead', 'tbody', 'tfoot'}, 'colgroup': {'col'}, 'thead': {'tr'}, 'tbody': {'tr'}, 'tfoot': {'tr'}, 'tr': {'td', 'th'}, 'select': {'option', 'optgroup'}, 'optgroup': {'option'}}
TEXT_ONLY = {'textarea', 'option'}
URL_ATTRIBUTES = {'href', 'src', 'action', 'formaction', 'poster', 'cite', 'longdesc'}
# CSS and script-bearing attributes are intentionally outside this first binding.
FORBIDDEN_ATTRIBUTES = {'style', 'srcdoc', 'srcset', 'ping', 'background', 'xmlns', 'xlink:href'}
INTERACTIVE = {'a', 'button', 'input', 'select', 'textarea', 'details', 'label'}
SCALARS = set('String StringView Bool Scalar Byte Int Int64 Int32 Int16 Int8 UInt UInt64 UInt32 UInt16 UInt8 Float Float32 Decimal BigInt Duration Timestamp Instant'.split())


@dataclass
class Finding(Exception):
    code: str
    message: str
    offset: int


@dataclass
class Hole:
    index: int
    mode: str                         # text, attribute, URL, fragment, CSRF
    type: str


@dataclass
class Element:
    tag: str
    opening: list
    children: list = field(default_factory=list)


def escape(text: str, attribute: bool = False) -> str:
    for old, new in [('&', '&amp;'), ('<', '&lt;'), ('>', '&gt;'), ('\0', '\ufffd'), ('\r', '&#13;')]:
        text = text.replace(old, new)
    if attribute:
        text = text.replace('"', '&quot;').replace("'", '&#39;')
    return text


def inner_type(t: str):
    if t.endswith('?'):
        return 'optional', t[:-1]
    if t.startswith('List[') and t.endswith(']'):
        return 'list', t[5:-1]
    return '', t


def leaf_type(t: str):
    while True:
        wrapper, inner = inner_type(t)
        if not wrapper:
            return inner
        t = inner


def category_type(t: str):
    t = leaf_type(t)
    return t[5:-1] if t.startswith('Html[') and t.endswith(']') else None


def safe_literal_url(value: str) -> bool:
    # Browser URL preprocessing removes tabs and newlines, then leading C0 controls.
    value = value.replace('\t', '').replace('\n', '').replace('\r', '').lstrip(''.join(map(chr, range(33))))
    if '\\' in value:
        return False
    scheme = re.match(r'^([A-Za-z][A-Za-z0-9+.-]*):', value)
    return scheme is None or scheme[1].lower() in {'http', 'https', 'mailto'}


class Verifier:
    def __init__(self, segments: list[str], types: list[str], category: str):
        self.types, self.category = types, category
        # Hole identity belongs to an absolute offset, never to a sentinel scalar.
        # Even a literal containing every Unicode scalar cannot forge or exhaust it.
        self.slots = {}
        parts, self.offsets, offset = [], [], 0
        for i, seg in enumerate(segments):
            parts.append(seg)
            self.offsets.extend(range(offset, offset + len(seg)))
            offset += len(seg)
            if i < len(types):
                self.slots[len(self.offsets)] = i
                parts.append('\uffff')
                self.offsets.append(offset)
                offset += 1             # callers remap placeholder offsets through segment spans
        self.text = ''.join(parts)
        self.i = 0
        self.stack: list[Element] = []
        self.root: list = []

    def bad(self, code, message, offset=None):
        raise Finding(code, message, self.i if offset is None else offset)

    def emit(self, part):
        (self.stack[-1].children if self.stack else self.root).append(part)

    def parents(self):
        return [e.tag for e in self.stack]

    def admits_text(self):
        if not self.stack:
            return self.category in {'Phrasing', 'Flow', 'Body'}
        return self.stack[-1].tag in PHRASING_PARENTS | FLOW_PARENTS | TEXT_ONLY

    def hole(self, index, mode, at):
        t = self.types[index]
        leaf = leaf_type(t)
        cat = category_type(t)
        if mode == 'URL':
            if t != 'SafeUrl':
                self.bad('E-EMB-004', 'a URL attribute hole must be one SafeUrl value', at)
        elif mode == 'attribute':
            if leaf not in SCALARS | {'Never'}:
                self.bad('E-EMB-004', 'an attribute hole takes only scalars, strings, optionals and lists of them', at)
        else:
            parent = self.stack[-1].tag if self.stack else None
            ancestors = self.parents()
            if cat:
                allowed = False
                if cat == 'Items':
                    allowed = parent in {'ul', 'ol'} or parent is None and self.category == 'Items'
                elif cat == 'Rows':
                    allowed = parent in {'tbody', 'thead', 'tfoot'} or parent is None and self.category == 'Rows'
                elif cat == 'Phrasing':
                    allowed = self.admits_text() and parent not in TEXT_ONLY and not {'a', 'button', 'label'} & set(ancestors)
                elif cat in {'Flow', 'Body'}:
                    allowed = (parent in FLOW_PARENTS or parent is None and self.category in {'Flow', 'Body'}) and not {'a', 'button', 'p'} & set(ancestors)
                    if cat == 'Body':
                        allowed = allowed and self.category == 'Body' and 'form' not in ancestors
                allowed = allowed and not {'a', 'button', 'label'} & set(ancestors)
                if not allowed:
                    self.bad('E-EMB-004', f'Html[{cat}] is not insertion-stable in this content model', at)
                mode = 'fragment'
            elif leaf == 'CsrfToken':
                if t != 'CsrfToken' or not self.admits_text() or parent in TEXT_ONLY or {'a', 'button', 'label'} & set(ancestors):
                    self.bad('E-EMB-003', 'a CsrfToken requires an input-admitting text context', at)
                mode = 'CSRF'
            elif not self.admits_text():
                self.bad('E-EMB-003', 'this element admits no text hole', at)
            elif leaf not in SCALARS | {'Never'}:
                self.bad('E-EMB-004', 'a text hole takes scalars, strings, optionals, lists, a fitting Html category or CsrfToken', at)
        return Hole(index, mode, t)

    def child(self, tag, at):
        parent = self.stack[-1].tag if self.stack else None
        ancestors = self.parents()
        if parent is None:
            allowed = {'Items': {'li'}, 'Rows': {'tr'}, 'Phrasing': PHRASING, 'Flow': FLOW, 'Body': FLOW | {'form'}}[self.category]
        elif parent in SPECIAL_CHILDREN:
            allowed = SPECIAL_CHILDREN[parent]
        elif parent in PHRASING_PARENTS:
            allowed = PHRASING
        elif parent in TEXT_ONLY:
            allowed = set()
        else:
            allowed = FLOW | ({'form'} if self.category == 'Body' else set())
            if parent == 'details': allowed = allowed | {'summary'}
            if parent == 'fieldset': allowed = allowed | {'legend'}
            if parent == 'figure': allowed = allowed | {'figcaption'}
        if tag not in allowed:
            self.bad('E-EMB-002', f'<{tag}> is not admitted by {parent or self.category}', at)
        if self.category == 'Phrasing' and tag not in PHRASING:
            self.bad('E-EMB-002', 'Phrasing admits phrasing elements at every depth', at)
        if tag == 'form' and ('form' in ancestors or self.category != 'Body'):
            self.bad('E-EMB-002', 'a form requires Body and cannot be nested in a form', at)
        if tag in {'a', 'button', 'label'} and tag in ancestors:
            self.bad('E-EMB-002', f'<{tag}> cannot nest inside itself', at)
        if tag in INTERACTIVE and 'button' in ancestors:
            self.bad('E-EMB-002', 'a button cannot contain interactive content', at)
        if tag in INTERACTIVE and 'a' in ancestors:
            self.bad('E-EMB-002', 'an anchor cannot contain interactive content', at)

    def finish_element(self, element, at):
        tags = [child.tag for child in element.children if isinstance(child, Element)]
        significant = [child.tag if isinstance(child, Element) else '#text' for child in element.children if not isinstance(child, str) or child.strip() and not child.startswith('<!--')]
        if element.tag == 'table':
            order = {'caption': 0, 'colgroup': 1, 'thead': 2, 'tbody': 3, 'tfoot': 4}
            if any(tags.count(tag) > 1 for tag in ('caption', 'thead', 'tfoot')) or any(order[a] > order[b] for a, b in zip(tags, tags[1:])):
                self.bad('E-EMB-002', 'table children must be caption, colgroups, one thead, tbodies and one tfoot, in that order', at)
        for owner, special in (('details', 'summary'), ('fieldset', 'legend')):
            if element.tag == owner and (tags.count(special) > 1 or special in tags and significant[0] != special):
                self.bad('E-EMB-002', special + ' must be the first element, and occur at most once', at)
        if element.tag == 'figure' and (tags.count('figcaption') > 1 or 'figcaption' in tags and significant[0] != 'figcaption' and significant[-1] != 'figcaption'):
            self.bad('E-EMB-002', 'figcaption occurs at most once, first or last', at)

    def whitespace(self):
        while self.i < len(self.text) and self.text[self.i] in ' \t\n\r\f':
            self.i += 1

    def word(self):
        start = self.i
        while self.i < len(self.text) and self.text[self.i] not in ' \t\n\r\f=/>':
            if self.i in self.slots:
                self.bad('E-EMB-003', 'a hole cannot form a tag or attribute name')
            self.i += 1
        value = self.text[start:self.i]
        if not re.fullmatch(r'[a-z][a-z0-9-]*', value):
            self.bad('E-EMB-002', 'element and attribute names use lower-case ASCII names', start)
        return value

    def attribute(self, name, at):
        end = self.i
        self.whitespace()
        if self.i >= len(self.text) or self.text[self.i] != '=':
            self.i = end
            return [' ' + name]
        self.i += 1
        self.whitespace()
        quote = self.text[self.i] if self.i < len(self.text) and self.text[self.i] in '\"\'' else None
        if quote: self.i += 1
        start = self.i
        value = []
        literal = ''
        while self.i < len(self.text):
            c = self.text[self.i]
            if (quote and c == quote) or (not quote and c in ' \t\n\r\f>'):
                break
            if self.i in self.slots:
                if literal:
                    value.append(escape(html_std.unescape(literal), True)); literal = ''
                value.append(self.hole(self.slots[self.i], 'URL' if name in URL_ATTRIBUTES else 'attribute', self.i))
            elif not quote and c in '<`=\"\'':
                self.bad('E-EMB-002', 'invalid character in an attribute value')
            else:
                literal += c
            self.i += 1
        if literal:
            value.append(escape(html_std.unescape(literal), True))
        if quote:
            if self.i >= len(self.text): self.bad('E-EMB-002', 'unclosed attribute value', at)
            self.i += 1
        elif self.i == start:
            self.bad('E-EMB-002', 'missing attribute value', at)
        holes = [p for p in value if isinstance(p, Hole)]
        if holes and not quote and (len(value) != 1 or len(holes) != 1):
            self.bad('E-EMB-003', 'an unquoted hole must be the whole attribute value', start)
        if name in URL_ATTRIBUTES:
            if holes and (len(value) != 1 or len(holes) != 1):
                self.bad('E-EMB-003', 'a SafeUrl hole must be the whole URL attribute value', start)
            if not holes and not safe_literal_url(html_std.unescape(self.text[start:self.i - (1 if quote else 0)])):
                self.bad('E-EMB-002', 'unsafe literal URL scheme', start)
        return [' ' + name + '="', *value, '"']

    def run(self):
        if self.category not in CATEGORIES:
            self.bad('E-EMB-004', 'a block needs Html[Phrasing], Html[Flow], Html[Body], Html[Items] or Html[Rows]', 0)
        while self.i < len(self.text):
            start = self.i
            c = self.text[self.i]
            if self.i in self.slots:
                self.emit(self.hole(self.slots[self.i], 'text', self.i)); self.i += 1
            elif self.text.startswith('<!--', self.i):
                end = self.text.find('-->', self.i + 4)
                if end < 0: self.bad('E-EMB-002', 'unclosed HTML comment')
                body = self.text[self.i + 4:end]
                for j, ch in enumerate(body):
                    if self.i + 4 + j in self.slots: self.bad('E-EMB-003', 'a hole cannot occur in a comment', self.i + 4 + j)
                if '--' in body or body.startswith('>') or body.startswith('->') or body.endswith('-'):
                    self.bad('E-EMB-002', 'malformed HTML comment')
                self.emit(self.text[self.i:end + 3]); self.i = end + 3
            elif self.text.startswith('</', self.i):
                self.i += 2
                tag = self.word(); self.whitespace()
                if self.i >= len(self.text) or self.text[self.i] != '>': self.bad('E-EMB-002', 'malformed end tag', start)
                if not self.stack or self.stack[-1].tag != tag: self.bad('E-EMB-002', 'stray or mis-nested end tag', start)
                self.finish_element(self.stack[-1], start)
                self.stack.pop(); self.i += 1
            elif c == '<':
                self.i += 1
                tag = self.word()
                if tag in {'script', 'style'}:
                    end = self.text.find('</' + tag, self.i)
                    hole_at = next((j for j in range(self.i, len(self.text) if end < 0 else end) if j in self.slots), None)
                    if hole_at is not None: self.bad('E-EMB-003', 'a hole cannot occur in script or style', hole_at)
                if tag not in ELEMENTS: self.bad('E-EMB-002', f'<{tag}> is outside the v0.4 element set', start)
                self.child(tag, start)
                opening, seen = ['<' + tag], set()
                while True:
                    old = self.i
                    self.whitespace()
                    if self.i >= len(self.text): self.bad('E-EMB-002', 'unclosed start tag', start)
                    if self.text[self.i] == '>':
                        self.i += 1; break
                    if self.text.startswith('/>', self.i):
                        if tag not in VOID: self.bad('E-EMB-002', 'only void elements may use />')
                        self.i += 2; break
                    if self.i == old: self.bad('E-EMB-002', 'attributes must be separated by whitespace')
                    at = self.i
                    attr = self.word()
                    if attr in seen: self.bad('E-EMB-002', 'duplicate attribute', at)
                    seen.add(attr)
                    if attr.startswith('on') or attr in FORBIDDEN_ATTRIBUTES:
                        # Any hole in this value gets the contextual record; literal script/CSS
                        # attributes are rejected as tree/attribute findings too.
                        end = self.text.find('>', self.i)
                        hole_at = next((j for j in range(self.i, len(self.text) if end < 0 else end) if j in self.slots), None)
                        if hole_at is not None: self.bad('E-EMB-003', 'a hole cannot occur in a script or style attribute', hole_at)
                        self.bad('E-EMB-002', 'script and style attributes are outside the binding', at)
                    opening.extend(self.attribute(attr, at))
                opening.append('>')
                element = Element(tag, opening)
                self.emit(element)
                if tag not in VOID: self.stack.append(element)
            else:
                while self.i < len(self.text) and self.text[self.i] != '<' and self.i not in self.slots:
                    self.i += 1
                value = self.text[start:self.i]
                if not self.admits_text() and html_std.unescape(value).strip(' \t\n\r\f'):
                    self.bad('E-EMB-002', 'this content model admits no non-whitespace text', start)
                self.emit(escape(html_std.unescape(value)))
        if self.stack:
            self.bad('E-EMB-002', 'unclosed element <' + self.stack[-1].tag + '>', len(self.text))
        return self.root


def verify(segments, types, category='Flow'):
    return Verifier(segments, types, category).run()


def string_literal(value):
    # Fortis string escapes, not JSON (which has incompatible Unicode escapes).
    return '"' + value.replace('\\', '\\\\').replace('"', '\\"').replace('$', '\\$').replace('\0', '\\0').replace('\r', '\\r').replace('\n', '\\n').replace('\t', '\\t') + '"'


def joined(parts):
    return 'String.join(List[String].of(' + ', '.join(parts) + '), "")'


def escaped(expression, attribute=False):
    result = expression
    for old, new in [('&', '&amp;'), ('<', '&lt;'), ('>', '&gt;'), ('\0', '\ufffd'), ('\r', '&#13;')] + ([('"', '&quot;'), ("'", '&#39;')] if attribute else []):
        result += '.replace(' + string_literal(old) + ', ' + string_literal(new) + ')'
    return result


def render_part(expression, t, mode, depth=0):
    wrapper, inner = inner_type(t)
    if wrapper:
        var = 'htmlPart' + str(depth)
        rendered = render_part(var, inner, mode, depth + 1)
        if wrapper == 'optional':
            return '(match ' + expression + ' { null => String.empty()\npresent(' + var + ') => ' + rendered + '\n})'
        mapped = '(' + expression + ').map(pure fn(' + var + ') => ' + rendered + ')'
        return 'String.join(' + mapped + ', "")'
    if t == 'Never': return 'String.empty()'
    if mode == 'fragment': return '"${(' + expression + ').content}"'
    if mode == 'CSRF': return '(' + expression + ').markup()'
    if mode == 'URL': expression = '(' + expression + ').value'
    return escaped('"${' + expression + '}"', mode in {'attribute', 'URL'})


def core_markup(nodes, sources, rendered=False):
    parts = []
    for node in nodes:
        if isinstance(node, str): parts.append(string_literal(node))
        elif isinstance(node, Hole): parts.append(sources[node.index] if rendered else render_part(sources[node.index], node.type, node.mode))
        else:
            parts.append(core_markup(node.opening, sources, rendered))
            if node.tag not in VOID:
                content = core_markup(node.children, sources, rendered)
                if node.tag in {'pre', 'listing', 'textarea'}:
                    content = '(fn(htmlText: String) String => if htmlText.startsWith("\\n") { give String.join(List[String].of("\\n", copy htmlText), "") } else { give copy htmlText })(' + content + ')'
                parts.append(content)
                parts.append(string_literal('</' + node.tag + '>'))
    return joined(parts)


def render(nodes, values):
    """Independent value-level renderer for shared goldens; production executes core_markup."""
    out = []
    def part(v, t, mode):
        wrapper, inner = inner_type(t)
        if wrapper == 'optional': return '' if v is None else part(v, inner, mode)
        if wrapper == 'list': return ''.join(part(x, inner, mode) for x in v)
        if mode == 'fragment': return v
        if mode == 'CSRF': return '<input type="hidden" name="_csrf" value="' + escape(v, True) + '">'
        value = ('true' if v else 'false') if isinstance(v, bool) else str(v)
        return escape(value, mode in {'attribute', 'URL'})
    for node in nodes:
        if isinstance(node, str): out.append(node)
        elif isinstance(node, Hole): out.append(part(values[node.index], node.type, node.mode))
        else:
            out.append(render(node.opening, values))
            if node.tag not in VOID:
                content = render(node.children, values)
                if node.tag in {'pre', 'listing', 'textarea'} and content.startswith('\n'): content = '\n' + content
                out.extend([content, '</' + node.tag + '>'])
    return ''.join(out)


# Only parser nodes created after successful binding verification enter this map.
# Its key includes the exact token text: changing source invalidates the expansion.
EXPANSIONS = {}


def expansion_file(file):
    """A module's identity for its blocks' expansions: the file itself, whether the checker names it from the checkout
    (a module with models, checker.decls.root_relative) or the interpreter's link from where the command runs (D-2660)."""
    from pathlib import Path
    given = Path(file)
    path = given.resolve()
    if not given.is_absolute() and not path.is_file():
        rooted = Path(__file__).resolve().parents[1] / given
        if rooted.is_file():
            path = rooted.resolve()
    return str(path)


def type_label(typer, typ):
    from checker.types import LoanT, Refined, OptionalT, Named
    from checker.literals import concrete
    while isinstance(typ, (LoanT, Refined)):
        typ = typ.inner if isinstance(typ, LoanT) else typ.base
    typ = concrete(typ)
    if isinstance(typ, OptionalT):
        return type_label(typer, typ.inner) + '?'
    if isinstance(typ, Named):
        if not typ.package and typ.origin in {'', 'fortis.prelude'} and typ.name == 'List' and len(typ.args) == 1:
            return 'List[' + type_label(typer, typ.args[0]) + ']'
        if not typ.package and typ.origin in {'', 'fortis.prelude'} and typ.name in SCALARS | {'Never'}:
            return typ.name
        decl = typer.decl_of(typ)
        if decl is not None:
            if decl.module == 'fortis.web.ssr' and decl.name in {'Html', 'SafeUrl'}:
                if decl.name == 'SafeUrl': return 'SafeUrl'
                if len(typ.args) == 1:
                    cat = typer.decl_of(typ.args[0])
                    if cat is not None and cat.module == 'fortis.web.ssr' and cat.name in CATEGORIES:
                        return 'Html[' + cat.name + ']'
            if decl.module == 'fortis.http.server' and decl.name == 'CsrfToken': return 'CsrfToken'
    return '<unsupported:' + typ.show() + '>'


def check_block(typer, node, token, env, expected):
    # A rejected block has no elaborated evaluation. Keep diagnostics from the
    # holes, but discard their speculative ownership and cleanup state, as Rust
    # does before checking the expansion. Python commits the original hole walk
    # for an accepted block: checked_core checks only the generated rendering.
    import copy
    from checker.types import Unknown
    saved = (typer.own.copy(), list(typer.in_flight), list(typer.handing),
             typer.facts.copy(), list(typer.carried), list(typer.temporary_borrows))
    drops = copy.deepcopy(typer.drops)
    before = len(typer.records)
    result = _check_block(typer, node, token, env, expected)
    if isinstance(result, Unknown) or any(r['code'].startswith('E-EMB-') for r in typer.records[before:]):
        (typer.own, typer.in_flight, typer.handing, typer.facts,
         typer.carried, typer.temporary_borrows) = saved
        if typer.drops is not None:
            # Enclosing block walks hold this frame, so restore it in place.
            typer.drops.clear()
            typer.drops.update(drops)
    return result


def _check_block(typer, node, token, env, expected):
    import os
    import copy
    import lexer
    import tree
    from checker.types import Named, Unknown
    block = lexer.scan_block(token.text, line=token.line, col=token.col)
    def record(code, message, line, col):
        typer.rec(code, message, 'LANG-16-01', lexer.Token('BLOCK', token.text, line, col), {'binding': block.tag, 'context': 'html block'})
    types, expressions = [], []
    before = len(typer.records)
    for k, (source, line, col) in enumerate(block.holes):
        try:
            expression = typer.dc.lib.rec.parse(typer.hole_tokens(token, k, source), 'expr')
        except Exception:
            typer.rec('E-SYN-013', 'a block hole must contain one complete Fortis expression', 'LANG-03-06', lexer.Token('BLOCK', source, line, col), {'expected_tokens': ['one Fortis expression'], 'found_token': source})
            return Unknown('malformed block hole')
        # Judge this hole alone, including when the function or an earlier hole
        # already failed. Keep the other summary facts (writes, terms, authority).
        effects_before = copy.deepcopy(typer.eff)
        for effect in list(typer.eff.effects):
            typer.eff.remove(effect)
        typ = typer.infer(expression, env)
        types.append(type_label(typer, typ))
        expressions.append(expression)
        bad = set(typer.eff.effects) & {'fail', 'suspend'}
        for effect in bad:
            typer.eff.remove(effect)
        typer.eff.imports(effects_before)
        typer.eff.sites.update(effects_before.sites)
        # Outcome/Future values are also refused by the closed HtmlPart type check.
        if bad:
            record('E-EMB-004', 'a block hole is infallible and non-suspending', line, col)
    wanted = type_label(typer, expected) if expected is not None else None
    category = category_type(wanted) if wanted is not None and not wanted.startswith('List[') else None
    if wanted is not None and category is None:
        record('E-EMB-004', 'a block needs an Html category as its expected type', token.line, token.col)
        return Unknown('block expected type')
    inferred_category = category is None
    if inferred_category:
        category = 'Body'
    # Verifier offsets count one slot per hole. The lexer positions index original
    # normalized text, including the hole mark and expression, not UTF-8 bytes.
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
    try:
        verified = verify(block.segments, types, category)
    except Finding as finding:
        line, col = positions[min(finding.offset, len(positions) - 1)]
        record(finding.code, finding.message, line, col)
        return Unknown('invalid HTML')
    if inferred_category:
        def contains_form(nodes):
            return any((isinstance(child, Hole) and category_type(child.type) == 'Body') or (isinstance(child, Element) and (child.tag == 'form' or contains_form(child.children))) for child in nodes)
        category = 'Body' if contains_form(verified) else 'Flow'
    result = Named('Html', (Named(category, origin='fortis.web.ssr'),), origin='fortis.web.ssr')
    params = [f'htmlValue{k}' for k in range(len(types))]
    modes = {}
    def collect(nodes):
        for child in nodes:
            if isinstance(child, Hole): modes[child.index] = child.mode
            elif isinstance(child, Element):
                collect(child.opening)
                collect(child.children)
    collect(verified)
    # Render each hole immediately to an owned String. A later hole may mutate
    # the earlier hole's source after its read has ended, as in string interpolation.
    # Gathering borrowed hole values in one callback would extend those loans.
    rendered = ['(pure fn(htmlPartValue: ' + typ + ') String => ' + render_part('htmlPartValue', typ, modes[k]) + ')(' + params[k] + ')' for k, typ in enumerate(types)]
    markup = core_markup(verified, rendered, rendered=True)
    body = 'Html[' + category + '](content: ' + markup + ')'
    declarations = ', '.join(p + ': ' + t for p, t in zip(params, types))
    function = 'pure fn(' + declarations + ') Html[' + category + '] => ' + body
    generated = checked_core(typer.dc.lib, function, declarations, category, body)
    expansion = copy.deepcopy(tree.find(generated, 'expr'))
    originals = dict(zip(params, expressions))
    for primary in tree.find_all(expansion, 'primaryExpr'):
        kids = primary[1]
        if len(kids) == 1 and isinstance(kids[0], lexer.Token) and kids[0].kind == 'LOWER' and kids[0].text in originals:
            old = kids[0]
            # Only these arguments came from source; they carry neither the
            # generated private-member permission nor the kit's naming scope.
            original = copy.deepcopy(originals[old.text])
            kids[:] = [lexer.Token('PUNCT', '(', old.line, old.col), original, lexer.Token('PUNCT', ')', old.line, old.col)]
    EXPANSIONS[(expansion_file(typer.dc.file), token.line, token.col, token.text)] = expansion
    typer.eff.add('alloc', 'proved', token)
    return result


def apply_expansions(mtree, file):
    import copy
    import os
    import tree
    import lexer
    def visit(node):
        if not tree.is_node(node): return
        kids = node[1]
        for i, child in enumerate(kids):
            if isinstance(child, lexer.Token) and child.kind == 'BLOCK':
                expansion = EXPANSIONS.get((expansion_file(file), child.line, child.col, child.text))
                if expansion is None:
                    # the checker named a module with models from the checkout, and the run from where it starts:
                    # the same file, so the same name and the same block at the same place (D-2660)
                    found = [v for (f, line, col, text), v in EXPANSIONS.items() if (line, col, text) == (child.line, child.col, child.text)
                             and os.path.basename(f) == os.path.basename(file)]
                    expansion = found[0] if len(found) == 1 else None
                if expansion is not None:
                    # The BLOCK is a primaryExpr's child; grouping preserves its
                    # original relationship to following calls/member suffixes.
                    kids[i:i + 1] = [lexer.Token('PUNCT', '(', child.line, child.col), copy.deepcopy(expansion), lexer.Token('PUNCT', ')', child.line, child.col)]
                    return
            visit(child)
    visit(mtree)
    return mtree


_CORE_CACHE = {}

def checked_core(library, function, declarations, category, body):
    import bindings
    import copy
    import lexer
    import tree
    from checker.decls import DeclChecker
    from checker.typer import Typer
    key = (id(library), function)
    if key in _CORE_CACHE:
        return _CORE_CACHE[key]
    imports = 'import fortis.web.ssr { Html, Flow, Phrasing, Body, Items, Rows, SafeUrl }\nimport fortis.http.server { CsrfToken }\n'
    source = imports + 'pure func htmlGenerated(' + declarations + ') Html[' + category + '] { return ' + body + ' }\n'
    module = library.rec.parse(lexer.lex(source), 'module')
    def mark(node):
        for token in tree.tokens(node):
            origin = None
            if token.kind == 'UPPER':
                origin = 'fortis.web.ssr' if token.text in CATEGORIES | {'Html', 'SafeUrl'} else ('fortis.http.server' if token.text == 'CsrfToken' else 'fortis.prelude')
            bindings.mark(token, 'html', origin)
    mark(module)
    dc = DeclChecker(library, '<html core>', 'htmlGenerated')
    dc.load(module)
    ty = Typer(dc)
    ty.run(module)
    if dc.records:
        raise RuntimeError('HTML core elaboration failed ordinary checking: ' + repr(dc.records) + '\n' + source)
    expression = library.rec.parse(lexer.lex(function), 'expr')
    mark(expression)
    result = tree.find(expression, 'lambda')
    _CORE_CACHE[key] = result
    return result
