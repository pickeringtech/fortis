"""Interpreter values for the page/form runtime, separate from the host's authentication path."""
from interpreter import web
from interpreter.values import Instance, EnumValue, Failure, FortisError


def instance(it, name, fields):
    if name == 'LocalPath':
        from interpreter.values import ClassInfo
        return Instance(ClassInfo(name, {"value": None}, {}, {}), fields)
    return Instance(it.web_classes[name], fields)


def field_desc(it, node, tenv):
    from interpreter.eval import find, direct_tokens, children, name
    tr = find(node, 'typeRef')
    tn = next(t.text for t in direct_tokens(tr) if t.kind == 'UPPER')
    if tn == 'Upload' and it.classes.get('Upload') is it.web_classes['Upload']:
        # the kit's `Upload` (Platform 4.2, Uploads; X-1408)
        return ('opt', ('upload',)) if any(getattr(k, 'text', '') == '?' for k in children(node)) else ('upload',)
    if tn == 'Secret':
        arg = next(find(a, 'type') for a in children(find(tr, 'typeArgs')) if name(a) == 'typeArg')
        d = ('secret',) + it.type_desc(arg, tenv)[1:]
        return ('opt', d) if any(getattr(k, 'text', '') == '?' for k in children(node)) else d
    return it.type_desc(node, tenv)


def schema(it, cls, tenv=None):
    rows, descs = [], []
    for field, node in cls.field_types.items():
        desc = field_desc(it, node, tenv or {})
        optional = desc[0] == 'opt'
        inner = desc[1] if optional else desc
        row = dict(name=field, optional=optional, kind=inner[0])
        if inner[0] == 'int':
            row.update(min=str(inner[1]), max=str(inner[2]))
            if inner[3] is not None: row['lo'] = str(inner[3])
            if inner[4] is not None: row['hi'] = str(inner[4])
        elif inner[0] in ('string', 'secret'):
            if inner[1] is not None: row['lo'] = str(inner[1])
            if inner[2] is not None: row['hi'] = str(inner[2])
        elif inner[0] == 'enum':
            row['variants'] = list(inner[1].variants)
        rows.append(row)
        descs.append(desc)
    return rows, descs


def form_desc(it, node):
    from interpreter.eval import find, children, name, tokens
    ta = find(node, 'typeArgs')
    arg = next(find(a, 'type') for a in children(ta) if name(a) == 'typeArg')
    target = next(t.text for t in tokens(arg) if t.kind == 'UPPER')
    cls = it.classes.get(target)
    if cls is None: raise FortisError("form target is not a class")
    ta = find(arg, 'typeArgs')
    args = [field_desc(it, find(a, 'type'), {}) for a in children(ta) if name(a) == 'typeArg'] if ta is not None else []
    rows, descs = schema(it, cls, dict(zip(cls.type_params, args)))
    return ('form', cls, rows, descs)


def upload(desc):
    """Whether a form's class has an `Upload` field: an upload form (X-1408)."""
    return desc[0] == 'form' and any(f['kind'] == 'upload' for f in desc[2])


def decode(it, desc, body):
    from interpreter.intrinsics import SecretVal, BytesVal
    _, cls, fields, descs = desc
    got = web.decode_parts(fields, body[0], body[1]) if isinstance(body, tuple) else web.decode(fields, body)
    if any(e is not None for e in got['errors']):
        return EnumValue('Form', 'Invalid', dict(shown=instance(it, 'Shown', dict(state=got['state']))))
    values = {}
    for f, d, v in zip(fields, descs, got['values']):
        inner = d[1] if d[0] == 'opt' else d
        if v is not None:
            if f['kind'] == 'int': v = int(v)
            elif f['kind'] == 'enum': v = EnumValue(inner[1].name, v)
            elif f['kind'] == 'secret': v = SecretVal(v)
            elif f['kind'] == 'upload': v = instance(it, 'Upload', dict(name=v['name'], mediaType=v['mediaType'], bytes=BytesVal(v['bytes'])))
        values[f['name']] = v
    return EnumValue('Form', 'Valid', dict(value=Instance(cls, values)))


def parse(it, owner, text):
    if not (web.local_path(text) if owner == 'LocalPath' else web.safe_url(text)):
        return Failure('path.invalid', {})
    return instance(it, owner, dict(value=text))


def page_html(it, p):
    return instance(it, 'Page', dict(body=p[0].fields['content'], title=p[1] if len(p) > 1 else None, location=None))


def page_redirect(it, p):
    return instance(it, 'Page', dict(body='', title=None, location=web.location(p[0].fields['value'])))


def shown_input(it, v, p):
    return instance(it, 'Html', dict(content=web.input_markup(v.fields['state'], p[0], p[1])))
