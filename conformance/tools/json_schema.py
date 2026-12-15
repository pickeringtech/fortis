"""A JSON Schema 2020-12 validator in the standard library alone (X-1409; the OpenAPI design's 1.3.8, item 2).

The gate depends on no third-party library, so it validates the OpenAPI documents `fortis openapi` writes, and the
answers a running service gives, with this module rather than the `jsonschema` package. It implements the 2020-12
dialect's assertions and the annotations that the `unevaluated` keywords read:

- core: `$id`, `$ref`, `$anchor`, `$dynamicAnchor`, `$dynamicRef` (resolved through the dynamic scope, as the
  OpenAPI 3.1 schemas need to apply their schema-object dialect), `$defs` and `definitions`;
- applicator: `allOf`, `anyOf`, `oneOf`, `not`, `if`/`then`/`else`, `dependentSchemas`, `prefixItems`, `items`,
  `contains`, `properties`, `patternProperties`, `additionalProperties`, `propertyNames`;
- unevaluated: `unevaluatedItems`, `unevaluatedProperties`;
- validation: `type`, `enum`, `const`, `multipleOf`, `maximum`, `exclusiveMaximum`, `minimum`, `exclusiveMinimum`,
  `maxLength`, `minLength`, `pattern`, `maxItems`, `minItems`, `uniqueItems`, `maxContains`, `minContains`,
  `maxProperties`, `minProperties`, `required`, `dependentRequired`;
- `format`, the content keywords and the meta-data keywords are annotations, as the OpenAPI dialect's
  format-annotation vocabulary has them; any other keyword is ignored, as 2020-12 says of unknown keywords.

Two things are narrower than the specification, and neither occurs in the OpenAPI schemas or in what the generator
writes: an `$id` is found only where a schema can stand (the applicators' subschemas and `$defs`), and a document
registered with `schema=False` (an OpenAPI document, whose schemas sit in places only OpenAPI knows) is reached by
JSON Pointer alone. A pattern is ECMA-262's: `$` matches only at the end, `\\d` only ASCII digits, and `(?<name>` names
a group; otherwise Python's `re` reads it.

    registry = Registry()
    registry.add(json.load(open("schema.json")))                 # under its own `$id`
    registry.add(document, "urn:fortis:openapi", schema=False)
    errors = registry.validate(instance, "https://example.com/schema")       # [] when it is valid
    errors = registry.validate(body, "urn:fortis:openapi#/components/schemas/Order")

Its own cases are tests/python/json_wire/test_json_schema.py. Where this file and the specification disagree, the
specification is right (https://json-schema.org/draft/2020-12/json-schema-core and json-schema-validation).
"""
from __future__ import annotations

import json
import re
from decimal import Decimal, InvalidOperation
from typing import Dict, List, Optional, Tuple
from urllib.parse import unquote, urldefrag, urljoin

# keywords whose value is one subschema, a map of subschemas or a list of them: where an `$id` or an anchor can stand
ONE = ("additionalProperties", "unevaluatedProperties", "items", "contains", "propertyNames", "not", "if", "then",
       "else", "unevaluatedItems", "contentSchema")
MAP = ("properties", "patternProperties", "$defs", "definitions", "dependentSchemas")
LIST = ("allOf", "anyOf", "oneOf", "prefixItems")
# keywords that no evaluation of this module applies: annotations, and the core's own
ANNOTATIONS = ("format", "contentEncoding", "contentMediaType", "contentSchema", "title", "description", "default",
               "deprecated", "readOnly", "writeOnly", "examples", "$comment", "$schema", "$vocabulary")
UNSUPPORTED = ("$recursiveRef", "$recursiveAnchor")    # 2019-09's: refused rather than ignored, so a schema of that
                                                     # draft is not taken for a 2020-12 one that passes everything


class SchemaError(Exception):
    """A schema this module cannot apply: an unresolvable reference, a reference cycle that consumes no input, a
    pattern Python cannot compile, or a keyword of another draft."""


class Error:
    """One reason an instance is not valid: where in the instance (a JSON Pointer), which keyword of which schema
    (the keyword's location, as the evaluation reached it), and why."""

    def __init__(self, path: str, keyword: str, message: str):
        self.path, self.keyword, self.message = path, keyword, message

    def __str__(self):
        return f"{self.path or '/'}: {self.message} ({self.keyword})"

    def __repr__(self):
        return f"Error({self.path!r}, {self.keyword!r}, {self.message!r})"


class Resource:
    """A schema resource: its URI, its root node, and the anchors declared within it."""

    def __init__(self, uri: str, root):
        self.uri, self.root = uri, root
        self.anchors: Dict[str, object] = {}
        self.dynamic: Dict[str, object] = {}


def join(base: str, ref: str) -> str:
    """`ref` resolved against `base` (RFC 3986): Python's urljoin, which leaves a fragment or a relative reference
    unresolved against a scheme it does not know as hierarchical (`urn:`, `tag:`), so those are joined here."""
    if ref.startswith("#"):
        return urldefrag(base)[0] + ref
    if re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", ref):
        return ref
    return urljoin(base, ref)


def pointer_token(token: str) -> str:
    return token.replace("~", "~0").replace("/", "~1")


def pointer(*tokens) -> str:
    """The JSON Pointer of these tokens (`pointer("paths", "/orders")` is `/paths/~1orders`)."""
    return "".join("/" + pointer_token(str(t)) for t in tokens)


def canonical(value):
    """A value's JSON equality key: numbers compare by value (1 and 1.0 alike), booleans are not numbers, and object
    members compare without their order."""
    if isinstance(value, bool) or value is None or isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, (int, float)):
        if isinstance(value, float) and value.is_integer():
            value = int(value)
        return "n" + repr(value)
    if isinstance(value, list):
        return "[" + ",".join(canonical(v) for v in value) + "]"
    if isinstance(value, dict):
        return "{" + ",".join(json.dumps(k) + ":" + canonical(v) for k, v in sorted(value.items())) + "}"
    raise TypeError(f"not a JSON value: {value!r}")


def json_type(value) -> str:
    """The JSON Schema type of a value: `integer` for a number with no fractional part."""
    if value is None:
        return "null"
    if isinstance(value, bool):
        return "boolean"
    if isinstance(value, int) or (isinstance(value, float) and value.is_integer()):
        return "integer"
    if isinstance(value, float):
        return "number"
    if isinstance(value, str):
        return "string"
    if isinstance(value, list):
        return "array"
    if isinstance(value, dict):
        return "object"
    raise TypeError(f"not a JSON value: {value!r}")


def number(value) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool)


def ecma(pattern: str) -> str:
    """An ECMA-262 regular expression as Python's `re` reads it alike: `$` outside a class matches only at the end
    (Python's also matches before a final line feed), `\\d` is an ASCII digit, `(?<name>` names a group."""
    out, i, in_class = [], 0, False
    while i < len(pattern):
        c = pattern[i]
        if c == "\\" and i + 1 < len(pattern):
            nxt = pattern[i + 1]
            if nxt == "d":
                out.append("0-9" if in_class else "[0-9]")
            elif nxt == "D" and not in_class:
                out.append("[^0-9]")
            else:
                out.append(pattern[i:i + 2])
            i += 2
            continue
        if in_class:
            in_class = c != "]"
            out.append(c)
        elif c == "[":
            in_class = True
            out.append(c)
            if pattern[i + 1:i + 2] == "]":       # `[]...]` is not ECMA's, but keep a leading `]` literal
                out.append("\\]")
                i += 1
        elif c == "$":
            out.append(r"\Z")
        elif pattern.startswith("(?<", i) and pattern[i + 3:i + 4] not in ("=", "!"):
            out.append("(?P<")
            i += 3
            continue
        else:
            out.append(c)
        i += 1
    return "".join(out)


_PATTERNS: Dict[str, "re.Pattern"] = {}


def compiled(pattern: str):
    found = _PATTERNS.get(pattern)
    if found is None:
        try:
            found = _PATTERNS[pattern] = re.compile(ecma(pattern))
        except re.error as error:
            raise SchemaError(f"the pattern {pattern!r} does not compile: {error}") from None
    return found


def multiple(value, of) -> bool:
    """Whether `value` is a multiple of `of`, by the decimal values the JSON text wrote (0.3 is a multiple of 0.1)."""
    if isinstance(value, int) and isinstance(of, int):
        return value % of == 0
    try:
        return (Decimal(repr(value)) % Decimal(repr(of))) == 0
    except InvalidOperation:
        return False


class Annotations:
    """What a successful evaluation evaluated: object members by name, array items by index (or every item)."""

    __slots__ = ("properties", "items", "all_items")

    def __init__(self):
        self.properties: set = set()
        self.items: set = set()
        self.all_items = False

    def merge(self, other: "Annotations"):
        self.properties |= other.properties
        self.items |= other.items
        self.all_items = self.all_items or other.all_items


class Registry:
    """The schema resources known by URI, and the evaluation of an instance against one of them."""

    def __init__(self):
        self.resources: Dict[str, Resource] = {}
        self.base_of: Dict[int, str] = {}           # id(node) -> the URI of the resource whose node it is
        self.keep: List[object] = []                # the registered documents, so that every id() above stays theirs

    # ------------------------------------------------------------------ registration

    def add(self, document, uri: Optional[str] = None, schema: bool = True) -> str:
        """Register a document under `uri`, else its own `$id`; with `schema`, also every resource and anchor it
        embeds. Returns the URI it is registered under."""
        own = document.get("$id") if isinstance(document, dict) and schema else None
        base = urldefrag(join(uri or "", own) if own else (uri or ""))[0]
        if not base:
            raise SchemaError("a document without an `$id` needs a URI")
        self.keep.append(document)
        if schema:
            self._resource(base, document)
            self._walk(document, base)
            if uri and urldefrag(uri)[0] != base:        # retrieved from one URI, named another by its `$id`
                self.resources.setdefault(urldefrag(uri)[0], self.resources[base])
        else:
            self._resource(base, document)
            self.base_of[id(document)] = base
        return base

    def _resource(self, uri: str, root) -> Resource:
        if uri in self.resources and self.resources[uri].root is not root:
            raise SchemaError(f"two resources have the URI {uri}")
        found = self.resources.get(uri)
        if found is None:
            found = self.resources[uri] = Resource(uri, root)
        return found

    def _walk(self, node, base: str):
        if not isinstance(node, dict):
            return
        own = node.get("$id")
        if isinstance(own, str):
            base = urldefrag(join(base, own))[0]
            self._resource(base, node)
        elif base not in self.resources:
            self._resource(base, node)
        self.base_of[id(node)] = base
        resource = self.resources[base]
        for key, table in (("$anchor", resource.anchors), ("$dynamicAnchor", resource.dynamic)):
            name = node.get(key)
            if isinstance(name, str):
                table[name] = node
                resource.anchors.setdefault(name, node)
        for key in ONE:
            if key in node:
                self._walk(node[key], base)
        for key in MAP:
            if isinstance(node.get(key), dict):
                for sub in node[key].values():
                    self._walk(sub, base)
        for key in LIST:
            if isinstance(node.get(key), list):
                for sub in node[key]:
                    self._walk(sub, base)
        if isinstance(node.get("dependencies"), dict):          # 2019-09's, which the 2020-12 meta-schema still has
            for sub in node["dependencies"].values():
                self._walk(sub, base)

    # ------------------------------------------------------------------ resolution

    def resolve(self, uri: str) -> Tuple[object, str]:
        """The node a URI names, and the URI of its resource."""
        base, fragment = urldefrag(uri)
        resource = self.resources.get(base)
        if resource is None:
            raise SchemaError(f"no schema is registered as {base}")
        fragment = unquote(fragment)
        if not fragment or fragment.startswith("/"):
            node = resource.root
            for token in fragment.split("/")[1:]:
                token = token.replace("~1", "/").replace("~0", "~")
                if isinstance(node, dict) and token in node:
                    node = node[token]
                elif isinstance(node, list) and token.isdigit() and int(token) < len(node):
                    node = node[int(token)]
                else:
                    raise SchemaError(f"{uri} names nothing: no {token!r}")
            return node, self.base_of.get(id(node), base) if isinstance(node, dict) else base
        if fragment not in resource.anchors:
            raise SchemaError(f"{uri} names nothing: no anchor {fragment!r} in {base}")
        return resource.anchors[fragment], base

    # ------------------------------------------------------------------ validation

    def validate(self, instance, uri: str) -> List[Error]:
        """Every reason `instance` does not satisfy the schema `uri` names; [] when it does."""
        node, base = self.resolve(uri)
        try:
            errors, _ = self._eval(instance, node, base, (base,), "", "", frozenset())
        except (TypeError, AttributeError, ValueError) as error:      # a keyword's value of the wrong JSON type
            raise SchemaError(f"{uri} is not a schema this module can apply: {error}") from None
        return errors

    def valid(self, instance, uri: str) -> bool:
        return not self.validate(instance, uri)

    def _eval(self, instance, schema, base, scope, ipath, spath, active):
        """(errors, annotations) of one schema applied to one instance. `scope` is the dynamic scope (the resources
        entered, outermost first); `active` the (schema, instance location) pairs being evaluated, so a reference
        cycle that consumes no input is refused rather than run forever."""
        ann = Annotations()
        if schema is True:
            return [], ann
        if schema is False:
            return [Error(ipath, spath or "#", "no value is allowed here")], ann
        if not isinstance(schema, dict):
            raise SchemaError(f"{spath or '#'}: a schema is an object or a boolean, not {json_type(schema)}")
        key = (id(schema), ipath)
        if key in active:
            raise SchemaError(f"{spath}: a reference cycle that consumes no input")
        active = active | {key}
        own = self.base_of.get(id(schema))
        if own and own != base:
            base = own
        if base != scope[-1]:
            scope = scope + (base,)
        for word in UNSUPPORTED:
            if word in schema:
                raise SchemaError(f"{spath}/{word}: a keyword of draft 2019-09, not 2020-12")
        errors: List[Error] = []

        def sub(value, subschema, where, at=ipath):
            e, a = self._eval(value, subschema, base, scope, at, f"{spath}/{where}", active)
            return e, a

        if "$ref" in schema:
            node, nbase = self.resolve(join(base, schema["$ref"]))
            e, a = self._eval(instance, node, nbase, scope, ipath, f"{spath}/$ref", active)
            errors += e
            if not e:
                ann.merge(a)
        if "$dynamicRef" in schema:
            node, nbase = self._dynamic(join(base, schema["$dynamicRef"]), scope)
            e, a = self._eval(instance, node, nbase, scope, ipath, f"{spath}/$dynamicRef", active)
            errors += e
            if not e:
                ann.merge(a)

        errors += self._assertions(instance, schema, ipath, spath)

        for word in ("allOf", "anyOf", "oneOf"):
            if word not in schema:
                continue
            results = [sub(instance, s, f"{word}/{i}") for i, s in enumerate(schema[word])]
            passed = [i for i, (e, _) in enumerate(results) if not e]
            if word == "allOf":
                for e, a in results:
                    errors += e
                if not errors:
                    for _, a in results:
                        ann.merge(a)
            elif word == "anyOf" and not passed:
                errors.append(Error(ipath, f"{spath}/anyOf", "matches none of the anyOf schemas: "
                                    + "; ".join(f"[{i}] {e[0]}" for i, (e, _) in enumerate(results))))
            elif word == "oneOf" and len(passed) != 1:
                why = ("none: " + "; ".join(f"[{i}] {e[0]}" for i, (e, _) in enumerate(results)) if not passed
                       else "more than one: " + ", ".join(str(i) for i in passed))
                errors.append(Error(ipath, f"{spath}/oneOf", f"matches {why}"))
            else:
                for i in passed:
                    ann.merge(results[i][1])
        if "not" in schema:
            e, _ = sub(instance, schema["not"], "not")
            if not e:
                errors.append(Error(ipath, f"{spath}/not", "matches the schema of `not`"))
        if "if" in schema:
            e, a = sub(instance, schema["if"], "if")
            if not e:
                ann.merge(a)
                if "then" in schema:
                    e2, a2 = sub(instance, schema["then"], "then")
                    errors += e2
                    if not e2:
                        ann.merge(a2)
            elif "else" in schema:
                e2, a2 = sub(instance, schema["else"], "else")
                errors += e2
                if not e2:
                    ann.merge(a2)

        if isinstance(instance, dict):
            errors += self._object(instance, schema, sub, ann, ipath, spath)
        if isinstance(instance, list):
            errors += self._array(instance, schema, sub, ann, ipath, spath)
        if errors:
            return errors, Annotations()
        return errors, ann

    def _dynamic(self, uri: str, scope) -> Tuple[object, str]:
        """`$dynamicRef`: resolved as `$ref` is, unless it names a dynamic anchor, when the outermost resource of
        the dynamic scope with a dynamic anchor of that name gives the schema."""
        node, base = self.resolve(uri)
        fragment = unquote(urldefrag(uri)[1])
        if fragment and not fragment.startswith("/") and self.resources[urldefrag(uri)[0]].dynamic.get(fragment) is node:
            for outer in scope:
                found = self.resources[outer].dynamic.get(fragment) if outer in self.resources else None
                if found is not None:
                    return found, outer
        return node, base

    def _assertions(self, instance, schema, ipath, spath) -> List[Error]:
        """The assertions that need no subschema: type, enum, const, and each type's bounds."""
        errors = []

        def fail(word, message):
            errors.append(Error(ipath, f"{spath}/{word}", message))

        if "type" in schema:
            wanted = schema["type"] if isinstance(schema["type"], list) else [schema["type"]]
            got = json_type(instance)
            if got not in wanted and not (got == "integer" and "number" in wanted):
                fail("type", f"{json_type(instance)} is not {' or '.join(wanted)}")
        if "enum" in schema and canonical(instance) not in {canonical(v) for v in schema["enum"]}:
            fail("enum", f"{json.dumps(instance)[:80]} is not one of {json.dumps(schema['enum'])[:200]}")
        if "const" in schema and canonical(instance) != canonical(schema["const"]):
            fail("const", f"{json.dumps(instance)[:80]} is not {json.dumps(schema['const'])[:80]}")
        if number(instance):
            if "multipleOf" in schema and not multiple(instance, schema["multipleOf"]):
                fail("multipleOf", f"{instance} is not a multiple of {schema['multipleOf']}")
            for word, ok in (("maximum", lambda v, b: v <= b), ("exclusiveMaximum", lambda v, b: v < b),
                             ("minimum", lambda v, b: v >= b), ("exclusiveMinimum", lambda v, b: v > b)):
                if word in schema and not ok(instance, schema[word]):
                    fail(word, f"{instance} is beyond the {word} {schema[word]}")
        if isinstance(instance, str):
            if "maxLength" in schema and len(instance) > schema["maxLength"]:
                fail("maxLength", f"{len(instance)} characters, more than {schema['maxLength']}")
            if "minLength" in schema and len(instance) < schema["minLength"]:
                fail("minLength", f"{len(instance)} characters, fewer than {schema['minLength']}")
            if "pattern" in schema and not compiled(schema["pattern"]).search(instance):
                fail("pattern", f"{json.dumps(instance)[:80]} does not match {schema['pattern']}")
        if isinstance(instance, list):
            if "maxItems" in schema and len(instance) > schema["maxItems"]:
                fail("maxItems", f"{len(instance)} items, more than {schema['maxItems']}")
            if "minItems" in schema and len(instance) < schema["minItems"]:
                fail("minItems", f"{len(instance)} items, fewer than {schema['minItems']}")
            if schema.get("uniqueItems") is True:
                seen = [canonical(v) for v in instance]
                if len(set(seen)) != len(seen):
                    fail("uniqueItems", "two items are equal")
        if isinstance(instance, dict):
            if "maxProperties" in schema and len(instance) > schema["maxProperties"]:
                fail("maxProperties", f"{len(instance)} members, more than {schema['maxProperties']}")
            if "minProperties" in schema and len(instance) < schema["minProperties"]:
                fail("minProperties", f"{len(instance)} members, fewer than {schema['minProperties']}")
            for name in schema.get("required", ()):
                if name not in instance:
                    fail("required", f"the member {name!r} is missing")
            for name, needs in (schema.get("dependentRequired") or {}).items():
                if name in instance:
                    for other in needs:
                        if other not in instance:
                            fail("dependentRequired", f"{name!r} is present without {other!r}")
        return errors

    def _object(self, instance, schema, sub, ann, ipath, spath) -> List[Error]:
        errors = []
        seen = set()
        for name, s in (schema.get("properties") or {}).items():
            if name in instance:
                seen.add(name)
                e, _ = sub(instance[name], s, f"properties/{pointer_token(name)}", f"{ipath}/{pointer_token(name)}")
                errors += e
        for pattern, s in (schema.get("patternProperties") or {}).items():
            for name in instance:
                if compiled(pattern).search(name):
                    seen.add(name)
                    e, _ = sub(instance[name], s, f"patternProperties/{pointer_token(pattern)}", f"{ipath}/{pointer_token(name)}")
                    errors += e
        if "additionalProperties" in schema:
            for name in instance:
                if name not in seen:
                    e, _ = sub(instance[name], schema["additionalProperties"], "additionalProperties", f"{ipath}/{pointer_token(name)}")
                    if e and schema["additionalProperties"] is False:
                        e = [Error(f"{ipath}/{pointer_token(name)}", f"{spath}/additionalProperties", f"the member {name!r} is not allowed")]
                    errors += e
            seen = set(instance)
        if "propertyNames" in schema:
            for name in instance:
                e, _ = sub(name, schema["propertyNames"], "propertyNames", f"{ipath}/{pointer_token(name)}")
                errors += e
        for name, s in (schema.get("dependentSchemas") or {}).items():
            if name in instance:
                e, a = sub(instance, s, f"dependentSchemas/{pointer_token(name)}")
                errors += e
                if not e:
                    ann.merge(a)
        ann.properties |= seen
        if "unevaluatedProperties" in schema:
            for name in instance:
                if name not in ann.properties:
                    e, _ = sub(instance[name], schema["unevaluatedProperties"], "unevaluatedProperties", f"{ipath}/{pointer_token(name)}")
                    if e and schema["unevaluatedProperties"] is False:
                        e = [Error(f"{ipath}/{pointer_token(name)}", f"{spath}/unevaluatedProperties", f"the member {name!r} is not allowed")]
                    errors += e
            ann.properties |= set(instance)
        return errors

    def _array(self, instance, schema, sub, ann, ipath, spath) -> List[Error]:
        errors = []
        prefix = schema.get("prefixItems") or []
        for i, s in enumerate(prefix[:len(instance)]):
            e, _ = sub(instance[i], s, f"prefixItems/{i}", f"{ipath}/{i}")
            errors += e
            ann.items.add(i)
        if "items" in schema:
            for i in range(len(prefix), len(instance)):
                e, _ = sub(instance[i], schema["items"], "items", f"{ipath}/{i}")
                if e and schema["items"] is False:
                    e = [Error(f"{ipath}/{i}", f"{spath}/items", f"no item is allowed past the first {len(prefix)}")]
                errors += e
            ann.all_items = True
        if "contains" in schema:
            matched = [i for i, v in enumerate(instance) if not sub(v, schema["contains"], "contains", f"{ipath}/{i}")[0]]
            low = schema.get("minContains", 1)
            if len(matched) < low:
                errors.append(Error(ipath, f"{spath}/contains", f"{len(matched)} items match `contains`, fewer than {low}"))
            if "maxContains" in schema and len(matched) > schema["maxContains"]:
                errors.append(Error(ipath, f"{spath}/maxContains", f"{len(matched)} items match `contains`, more than {schema['maxContains']}"))
            ann.items |= set(matched)
        if "unevaluatedItems" in schema and not ann.all_items:
            for i, v in enumerate(instance):
                if i not in ann.items:
                    e, _ = sub(v, schema["unevaluatedItems"], "unevaluatedItems", f"{ipath}/{i}")
                    if e and schema["unevaluatedItems"] is False:
                        e = [Error(f"{ipath}/{i}", f"{spath}/unevaluatedItems", "the item is not allowed")]
                    errors += e
            ann.all_items = True
        return errors
