"""Pages and typed forms (v0.4 R4/R5; Platform 4.2), paired with fortis-runtime::web.

Shown's private state contains only the field schema, non-secret text and messages. Typed values, including
passwords, live only in the decoding result and are discarded on Invalid.
"""
import json
import re

HTML = 'text/html; charset=utf-8'
HEADERS = [
    ('Content-Security-Policy', "default-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'"),
    ('X-Content-Type-Options', 'nosniff'), ('Referrer-Policy', 'same-origin'),
]


def escape(s, attribute=False):
    s = s.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;').replace('\0', '�').replace('\r', '&#13;')
    return s.replace('"', '&quot;').replace("'", '&#39;') if attribute else s


def location(path):
    """Location is ASCII on the wire; preserve the path's existing URI syntax and escapes."""
    return ''.join(chr(b) if b < 128 else f'%{b:02X}' for b in path.encode('utf-8'))


def document(body, title):
    return '<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>' + escape(title) + '</title></head><body>' + body + '</body></html>'


def error_document(status, code):
    return document('<h1>' + str(status) + '</h1><p>' + escape(code) + '</p>', str(status))


def url_text(s):
    return not any(ord(c) <= 32 or 127 <= ord(c) <= 159 or c == '\\' for c in s) and re.search(r'%(?![0-9a-fA-F]{2})', s) is None


def local_path(s):
    return s.startswith('/') and not s.startswith('//') and url_text(s)


def safe_url(s):
    if not url_text(s):
        return False
    first = re.split(r'[/?#]', s, maxsplit=1)[0]
    return ':' not in first or first.split(':', 1)[0].lower() in ('http', 'https', 'mailto')


def pairs(body):
    from interpreter.dispatch import query_pairs
    got = query_pairs(body.replace('+', ' '))
    if got is None:
        raise ValueError('http.bad_body')
    return got


def media_type(headers):
    values = [v for k, v in headers if k.lower() == 'content-type']
    if len(values) != 1:
        return False
    # Rust str::trim uses Unicode White_Space, which excludes Python's U+001C..U+001F.
    whitespace = ' \t\n\r\v\f\u0085\u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000'
    parts = [p.strip(whitespace).lower() for p in values[0].split(';')]
    return parts[0] == 'application/x-www-form-urlencoded' and all(p in ('charset=utf-8', 'charset="utf-8"') for p in parts[1:])


def message(f):
    k, lo, hi = f['kind'], f.get('lo'), f.get('hi')
    if k == 'upload':
        return 'Choose a file'
    if k == 'int':
        if lo is not None and hi is not None:
            return f'Enter a whole number from {lo} to {hi}'
        if lo is not None:
            return f'Enter a whole number of at least {lo}'
        if hi is not None:
            return f'Enter a whole number of at most {hi}'
        return 'Enter a whole number'
    if k == 'enum':
        return 'Choose ' + ' or '.join(f['variants'])
    if k == 'bool':
        return 'Choose this checkbox'
    if lo is not None and hi is not None:
        return f'Enter {lo} to {hi} characters'
    if lo is not None:
        return f'Enter at least {lo} characters'
    if hi is not None:
        return f'Enter at most {hi} characters'
    return 'Enter a password' if k == 'secret' else 'Enter text'


def bounded(n, lo, hi):
    return (lo is None or n >= int(lo)) and (hi is None or n <= int(hi))


def state(fields, text, errors):
    return json.dumps([fields, text, errors], ensure_ascii=False, separators=(',', ':'))


def blank(fields):
    return state(fields, [''] * len(fields), [None] * len(fields))


def decode(fields, body):
    return decode_pairs(fields, pairs(body))


def multipart_form(headers):
    """A multipart request's boundary, or the problem's (status, code) (Platform 4.2, Uploads; X-1408)."""
    from interpreter import multipart
    ok, b = multipart.boundary(headers)
    if ok == multipart.UNSUPPORTED:
        return None, (415, 'http.unsupported_media_type')
    if ok != 'ok':
        return None, (400, 'http.bad_body')
    return b, None


def decode_parts(fields, parts, file_limit=None):
    """An upload form's fields from a multipart body's parts: text parts decode as URL-encoded values do, taken
    literally; a file part binds an `Upload` field, as a dict of its name, media type and bytes (X-1408)."""
    from interpreter import multipart
    ps = [(p.name, p.text) for p in parts if p.file_name is None]
    files = [(p.name, p) for p in parts if p.file_name is not None and not p.absent()]
    return decode_pairs(fields, ps, files, file_limit)


def decode_pairs(fields, ps, files=(), file_limit=None):
    values, text, errors = [], [], []
    fields = [dict(f) for f in fields]
    for f in fields:
        vs = [v for k, v in ps if k == f['name']]
        fs = [p for k, p in files if k == f['name']]
        s = vs[0] if vs else ''
        k = f['kind']
        if k == 'bool':
            f['checked'] = bool(vs) and not (f.get('optional', False) and not s)
        text.append('' if k in ('secret', 'upload') else s)
        error, value = None, None
        if len(vs) + len(fs) > 1:
            error = 'Enter this field once'
        elif k == 'upload':
            from interpreter import multipart
            if vs:
                error = message(f)
            elif not fs:
                error = None if f.get('optional', False) else message(f)
            elif file_limit is not None and len(fs[0].data) > file_limit:
                error = 'Choose a file of at most ' + multipart.limit_text(file_limit)
            else:
                value = dict(name=multipart.file_name(fs[0].file_name), mediaType=multipart.media_type(fs[0].content_type), bytes=fs[0].data)
        elif fs:
            error = message(f)
        elif f.get('optional', False) and not s:
            pass
        elif k == 'bool':
            value = bool(vs)
        elif not vs:
            error = message(f)
        elif k == 'int':
            # Bound work before Python's arbitrary-width conversion; Fortis's largest integer has 20 digits.
            if len(s) > 21 or re.fullmatch(r'(0|-[1-9][0-9]*|[1-9][0-9]*)', s) is None:
                error = message(f)
            elif not bounded(int(s), f.get('min', str(-(2**63))), f.get('max', str(2**63-1))) or not bounded(int(s), f.get('lo'), f.get('hi')):
                error = message(f)
            else:
                value = s
        elif k == 'enum':
            if s in f['variants']:
                value = s
            else:
                error = message(f)
        elif bounded(len(s), f.get('lo'), f.get('hi')):
            value = s
        else:
            error = message(f)
        values.append(value)
        errors.append(error)
    return dict(values=values, text=text, errors=errors, state=state(fields, text, errors))


def shown_get(saved, field, error=False):
    fields, text, errors = json.loads(saved)
    i = next(i for i, f in enumerate(fields) if f['name'] == field)
    return errors[i] if error else text[i]


def input_markup(saved, field, label):
    fields, text, errors = json.loads(saved)
    i = next(i for i, f in enumerate(fields) if f['name'] == field)
    f, s, err = fields[i], text[i], errors[i]
    a = lambda s: escape(s, True)
    n = a(field)
    out = f'<label for="{n}">{escape(label)}</label>'
    common = f' id="{n}" name="{n}"'
    flags = '' if f.get('optional', False) or f['kind'] == 'bool' else ' required'
    if err is not None:
        flags += f' aria-invalid="true" aria-describedby="{n}-error"'
    k = f['kind']
    if k == 'enum':
        out += '<select' + common + flags + '>'
        # The empty choice makes a blank optional enum submit null and a required one await a choice.
        out += '<option value=""' + (' selected' if not s else '') + '></option>'
        for v in f['variants']:
            out += '<option value="' + a(v) + '"' + (' selected' if v == s else '') + '>' + escape(v) + '</option>'
        out += '</select>'
    else:
        typ = dict(int='number', bool='checkbox', secret='password', upload='file').get(k, 'text')
        out += '<input' + common + f' type="{typ}"'
        if k == 'bool':
            # Empty submitted checkbox values still mean true; blank has no error and empty text.
            out += ' checked' if f.get('checked', False) else ''
        elif k not in ('secret', 'upload'):
            out += ' value="' + a(s) + '"'
        out += flags + '>'
    if err is not None:
        out += f'<span id="{n}-error">{escape(err)}</span>'
    return out


# ---- downloads (Platform 4.2, Downloads; X-1408), paired with fortis-runtime::web::download_headers -------------------
DOWNLOAD = [('X-Content-Type-Options', 'nosniff'), ('Content-Security-Policy', "sandbox; default-src 'none'"),
            ('Cache-Control', 'private, no-cache')]
ATTR = frozenset("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789!#$&+-.^_`|~")


def download_headers(media_type, name):
    """A download's headers: its type, when the `files:` table knows it (otherwise `application/octet-stream`), an
    attachment with its name made safe, and a policy no browser runs it under as a page of the site."""
    from interpreter import files, multipart
    kind = multipart.media_type(media_type)
    known = next((t for t in files.TYPES.values() if t.split(';')[0] == kind), multipart.OCTET_STREAM)
    disposition = 'attachment'
    safe = multipart.file_name(name) if name is not None else ''
    if safe:
        plain = ''.join(c if ' ' <= c <= '~' and c not in '"\\' else '_' for c in safe)
        disposition += f'; filename="{plain}"'
        if plain != safe:
            disposition += "; filename*=UTF-8''" + ''.join(chr(b) if chr(b) in ATTR else f'%{b:02X}' for b in safe.encode('utf-8'))
    return [('Content-Type', known), ('Content-Disposition', disposition)] + DOWNLOAD
