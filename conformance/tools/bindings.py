"""The installed bindings of fenced blocks (Language Reference 3.8, 16): which tag each standard module installs,
and the provenance mark of the code a binding generates.

Importing a binding's module, in any form, installs its tag; a block whose tag names no installed binding is
`E-EMB-001`. An installed binding checks its block and elaborates it into ordinary core code. The tokens of that code
carry the binding's mark, which is the only permission to reach the private members its module keeps for generated
code (`Html`'s constructor and `content`, `SafeUrl.value`, `Regex`'s `fortisRegexBlock`). Source never carries a mark,
so source that spells the same code has no such permission (16.1).

One row per binding, mirrored by `fortis_syntax::blocks::BINDINGS` in the Rust toolchain:

  tag         the block's tag
  module      the module whose import installs it
  anchor      the name of that module a block counts as using, so the import is not reported unused
  checker     the Python module whose `check_block(typer, node, token, env, expected)` checks a block
  privileges  (module, declaration, member) that generated code may reach; the member "" is the constructor
"""
from __future__ import annotations

from dataclasses import dataclass


@dataclass(frozen=True)
class Binding:
    tag: str
    module: str
    anchor: str
    checker: str
    privileges: frozenset


BINDINGS = (
    Binding("html", "fortis.web.ssr", "Html", "checker.html",
            frozenset({("fortis.web.ssr", "Html", ""), ("fortis.web.ssr", "Html", "content"), ("fortis.web.ssr", "SafeUrl", "value")})),
    Binding("regex", "fortis.regex", "Regex", "checker.regex_binding",
            frozenset({("fortis.regex", "Regex", "fortisRegexBlock"), ("fortis.regex", "Regex", "fortisText"),
                       ("fortis.regex", "Regex", "fortisGroup"), ("fortis.regex", "Regex", "fortisOptionalGroup"),
                       ("fortis.regex", "Regex", "fortisDigits"), ("fortis.regex", "Regex", "fortisOptionalDigits")})),
    Binding("sqlite", "fortis.data.sqlite", "Sqlite", "checker.sql_binding",
            frozenset({("fortis.data", "Query", ""), ("fortis.data", "Change", ""), ("fortis.data", "ChangeReturning", ""),
                       ("fortis.data", "RawQuery", ""), ("fortis.data", "RawChange", "")})),
)
BY_TAG = {b.tag: b for b in BINDINGS}

MARK = "_block_generated"      # on a generated token: the tag of the binding whose elaboration made it
ORIGIN = "_block_origin"       # on a generated type name: the module it resolves in, whatever the source imports


def installed(import_paths) -> frozenset:
    """The tags a module's imports install: `import_paths` are the imported modules' paths, as lists of names."""
    modules = {".".join(path) for path in import_paths}
    return frozenset(b.tag for b in BINDINGS if b.module in modules)


def unbound_message(tag: str) -> str:
    """E-EMB-001's message: the tag, and which import installs each binding."""
    choices = [f"{b.module} for {b.tag}" for b in BINDINGS]
    listed = choices[0] if len(choices) == 1 else ", ".join(choices[:-1]) + " or " + choices[-1]
    return f"block tag `{tag}` names no installed binding; import {listed}"


def mark(token, tag: str, origin: str | None = None) -> None:
    """Mark a token of the code `tag`'s binding generated; `origin` places a type name in its module."""
    setattr(token, MARK, tag)
    if origin is not None:
        setattr(token, ORIGIN, origin)


def generated(token) -> str | None:
    """The tag of the binding that generated this token, or None for source."""
    return getattr(token, MARK, None)


def inherit(token, source) -> None:
    """Give a token made from a generated token (a hole's, a list literal's call) the same mark."""
    tag = generated(source)
    if tag is not None:
        setattr(token, MARK, tag)


def origin(token) -> str | None:
    return getattr(token, ORIGIN, None)


def privileged(token, module: str, declaration: str, member: str = "") -> bool:
    """Whether generated code at this token may reach a private member: the constructor when `member` is ""."""
    binding = BY_TAG.get(generated(token) or "")
    return binding is not None and (module, declaration, member) in binding.privileges
