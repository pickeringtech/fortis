"""Raw package metadata for model elaboration, before ordinary name resolution.

This pass never grants visibility: only exported declarations of an import's actual
module are considered, and the ordinary resolver still diagnoses invalid imports.
It reads raw source so elaborating one module cannot recursively elaborate another.
"""
from __future__ import annotations

from dataclasses import replace
import hashlib
from pathlib import Path
import re

import tree
import lexer
from checker import models

ROOT = Path(__file__).resolve().parents[1]
PRELUDE = ROOT / 'reference/library/prelude.ft'
SCALARS = models.INTEGERS | {'UInt', 'Byte', 'Float', 'Bool', 'String'}


def scalar_identity(name):
    return PRELUDE, {'Int64': 'Int', 'UInt': 'UInt64', 'Byte': 'UInt8'}.get(name, name)


def internal_type(identity):
    file, name = identity
    digest = hashlib.sha256(str(file).encode('utf-8')).hexdigest()[:16]
    return '!unbound.m' + digest + '.' + name


class Definitions(dict):
    """Imported type facts and constant initialisers in the caller's scope."""
    def __init__(self):
        super().__init__()
        self.constants = {}
        self.constant_types = {}
        self.identities = {}
        self.representations = {}

    def merged(self, local):
        result = Definitions()
        result.update(self)
        result.update(local)
        result.constants = self.constants
        result.constant_types = self.constant_types
        result.identities = self.identities
        result.representations = self.representations
        return result


class Sources:
    def __init__(self, text, file):
        given = Path(file)
        self.file = given.resolve()
        if not given.is_absolute() and not self.file.is_file() and (ROOT / given).is_file():
            # the interpreter's link names a module by its path from the checkout (checker.decls.root_relative), not
            # from where the command runs, which for a package of one's own is its folder (D-2450)
            self.file = (ROOT / given).resolve()
        self.texts = {self.file: text}
        self.parsed = {}
        self.packages = {}
        self.owners = {}
        self.shapes = {}
        self.found_models = {}
        self.package = None
        import project
        self.active_packages = project.model_packages()
        for package in self.active_packages:
            self.packages[Path(package.dir).resolve()] = package
            for module in package.modules.values():
                self.owners[Path(module.file).resolve()] = package
        for parent in self.file.parents:
            if (parent / 'project.yaml').is_file():
                self.package = self.load_package(parent)
                break

    def load_package(self, directory):
        import project
        directory = Path(directory).resolve()
        if directory in self.packages:
            return self.packages[directory]
        try:
            package = project.Package(str(directory))
        except (OSError, project.ManifestError, ValueError):
            return None
        self.packages[directory] = package
        for module in package.modules.values():
            self.owners[Path(module.file).resolve()] = package
        return package

    def parsed_source(self, file):
        if file not in self.parsed:
            try:
                text = self.texts.setdefault(file, file.read_bytes().decode('utf-8')) if file != self.file else self.texts[file]
            except (OSError, UnicodeError):
                text = ''
            self.parsed[file] = models.parse(text)
        return self.parsed[file]

    def declarations(self, file):
        parsed = self.parsed_source(file)
        return {d['name']: d for d in tree.declarations(parsed)} if parsed is not None else {}

    def imported_file(self, file, segments):
        path = '.'.join(segments)
        if path.startswith('fortis.'):
            candidates = [ROOT / 'reference/library' / (path.removeprefix('fortis.') + '.ft'),
                          ROOT / 'reference/library/kits' / (path + '.ft')]
            return next((p for p in candidates if p.is_file()), None)
        package = self.owners.get(file)
        if package is None:
            return None
        visible = [package.name, *package.dependencies]
        names = [name for name in visible if path == name or path.startswith(name + '.')]
        if not names:
            return None
        name = max(names, key=len)
        target = package
        if name != package.name:
            import project
            version = package.dependencies[name]
            target = next((p for p in self.packages.values() if p.name == name and p.version == version), None)
            if target is None:
                return None
        module_name = path[len(name):].lstrip('.') or target.root
        if target is not package and (module_name not in target.exports or target.is_test_path(module_name or '')):
            return None
        module = target.modules.get(module_name)
        return Path(module.file).resolve() if module else None

    def bindings(self, file):
        parsed = self.parsed_source(file)
        if parsed is None:
            return {}
        declarations = self.declarations(file)
        bindings = {name: (file, name) for name in declarations}
        for imp in tree.imports(parsed):
            target = self.imported_file(file, imp['path'])
            if target is None:
                continue
            exports = {name for name, d in self.declarations(target).items()
                       if d['exported'] or (d['kind'] == 'head' and any(t.text == 'model' for t in tree.direct_tokens(d['node'])))}
            if imp['members'] is not None:
                for name in imp['members']:
                    if name in exports:
                        bindings.setdefault(name, (target, name))
            else:
                alias = imp['alias'] or imp['path'][-1]
                if alias in declarations:
                    continue
                for name in sorted(exports):
                    bindings.setdefault(alias + '.' + name, (target, name))
        return bindings

    def resolve_shape(self, file, name, seen=()):
        identity = (file, name)
        if file == PRELUDE and name in SCALARS:
            return models.type_shape(name, {})
        if file == ROOT / 'reference/library/security.ft' and name == 'PasswordHash':
            return 'PasswordHash', False, False, [], None, None
        if identity in seen:
            return None
        if identity in self.shapes:
            return self.shapes[identity]
        parsed = self.parsed_source(file)
        if parsed is None:
            return None
        definitions, constants = models.definitions(parsed)
        if name not in definitions or definitions[name][0] not in ('type', 'enum'):
            return None
        if definitions[name][0] == 'enum':
            return models.type_shape(name, definitions)
        # Definitions keep their lexical environment, including a local declaration
        # shadowing a prelude scalar. Resolved imports cannot be rebound by callers.
        imported = self.imported_definitions(file, seen + (identity,))
        definitions.update(imported)
        constants = {**imported.constants, **constants}
        shape = models.type_shape(name, definitions, consts=constants)
        if shape is not None:
            self.shapes[identity] = shape
        return shape

    def imported_definitions(self, file, seen=()):
        definitions = Definitions()
        bindings = self.bindings(file)
        reverse = {}
        for spelling, identity in bindings.items():
            reverse.setdefault(identity, spelling)
        definitions.identities = {name: scalar_identity(name) for name in SCALARS}
        definitions.identities.update({spelling: scalar_identity(name) if target == PRELUDE and name in SCALARS else (target, name)
                                       for spelling, (target, name) in self.bindings(file).items()})

        expanded = set()
        def representation(spelling, identity):
            activation = spelling, identity
            if activation in expanded:
                return
            expanded.add(activation)
            target, name = identity
            raw, _ = models.definitions(self.parsed_source(target))
            definition = raw.get(name)
            if not definition or definition[0] != 'type':
                return
            value = ''.join(definition[1].split())
            base = value.removesuffix('?').split('<', 1)[0]
            underlying = self.bindings(target).get(base)
            if underlying is None and base in SCALARS:
                underlying = scalar_identity(base)
            if underlying is None:
                return
            rebound = reverse.get(underlying, internal_type(underlying))
            if rebound not in definitions:
                shape = self.resolve_shape(*underlying, seen)
                if shape is None:
                    return
                definitions[rebound] = ('resolved', shape)
                definitions.identities[rebound] = underlying
            definitions.representations[spelling] = rebound + value[len(base):]
            representation(rebound, underlying)

        for spelling, (target, name) in self.bindings(file).items():
            if target == file:
                continue
            shape = self.resolve_shape(target, name, seen)
            if shape is not None:
                definitions[spelling] = ('resolved', shape)
                # Keep each nominal layer, including representations the importer
                # need not name when consuming an exported typed constant.
                representation(spelling, (target, name))
            else:
                # A non-column declaration must still shadow a builtin spelling.
                definitions[spelling] = ('other', None)
        definitions.constants = self.imported_constants(file)
        definitions.constant_types = definitions.constants.types
        return definitions

    def imported_constants(self, file):
        bindings = self.bindings(file)
        reverse = {}
        for spelling, identity in bindings.items():
            reverse.setdefault(identity, spelling)

        def expression(target, name, seen=(), annotation=False):
            identity = (target, name)
            if identity in seen:
                return None
            parsed = self.parsed_source(target)
            if parsed is None:
                return None
            _, constants = models.definitions(parsed)
            if name not in constants:
                return None
            scope = self.bindings(target)
            initialiser = constants.types.get(name) if annotation else constants[name]
            if initialiser is None: return None
            initialiser = ''.join(t.text for t in lexer.lex(initialiser) if t.kind not in ('NL', 'EOF'))

            def substitute(match):
                value = match.group()
                if value.startswith('"'):
                    return value
                # Longest prefix is the declaration; the remaining suffix may
                # name an enum variant. Literal spellings are never rebound.
                parts = value.split('.')
                for end in range(len(parts), 0, -1):
                    prefix = '.'.join(parts[:end])
                    referenced = scope.get(prefix)
                    if referenced is None:
                        continue
                    ref_file, ref_name = referenced
                    declaration = self.declarations(ref_file).get(ref_name)
                    if declaration is not None and declaration['kind'] == 'const':
                        expanded = expression(ref_file, ref_name, seen + (identity,))
                        if expanded is None:
                            raise ValueError('cyclic constant')
                        return expanded if match.span() == (0, len(initialiser)) else '(' + expanded + ')'
                    rebound = reverse.get(referenced)
                    if rebound is None:
                        # Preserve a non-visible constructor's identity as a
                        # distinct name. It cannot match a caller's nominal type.
                        rebound = internal_type(referenced)
                    return '.'.join([rebound, *parts[end:]])
                if value in models.INTEGERS | {'Float', 'Bool', 'String'} and value in bindings:
                    return '!builtin.' + value
                return value
            try:
                return re.sub(r'"(?:\\.|[^"\\])*"|(?<![A-Za-z_0-9])[A-Za-z_][A-Za-z_0-9]*(?:\.[A-Za-z_][A-Za-z_0-9]*)*', substitute, initialiser)
            except ValueError:
                return None

        constants = models.Constants()
        for spelling, (target, name) in bindings.items():
            if target == file:
                continue
            value = expression(target, name)
            if value is not None:
                constants[spelling] = value
                annotation = expression(target, name, annotation=True)
                if annotation is not None: constants.types[spelling] = annotation
        return constants

    def module_models(self, file):
        if file not in self.found_models:
            self.parsed_source(file)
            found, problems = models.analyse(self.texts.get(file, ''), self.imported_definitions(file))
            self.found_models[file] = {m.name: m for m in found} if not problems else {}
        return self.found_models[file]

    def visible_models(self, file):
        visible, identities = [], {}
        for spelling, (target, name) in self.bindings(file).items():
            model = self.module_models(target).get(name)
            if model is not None:
                visible.append(replace(model, name=spelling))
                identities[spelling] = (target, name)
        return visible, identities


def package_context(text, file):
    """Return (imported definitions, visible model aliases, local where combinations).

    Definitions use ``('resolved', type_shape_tuple)`` to retain their origin's
    scalar identity. Visible models include local models and imported models under
    precisely the names this module binds. Combination sets are indexed by local
    declaration name and contain sorted zero-based column indices.
    """
    sources = Sources(text, file)
    definitions = sources.imported_definitions(sources.file)
    visible, _ = sources.visible_models(sources.file)
    combinations = {name: set() for name in sources.module_models(sources.file)}
    files = [sources.file]
    if sources.package:
        packages = sources.active_packages or (sources.package,)
        files = sorted({Path(m.file).resolve() for p in packages for m in p.modules.values()})
        if sources.file not in files:
            files.append(sources.file)
    for module_file in files:
        candidates, identities = sources.visible_models(module_file)
        calls, _ = models.where_calls(sources.texts.get(module_file, ''), candidates)
        for name, fields, _ in calls:
            target, declaration = identities[name]
            if target == sources.file:
                combinations.setdefault(declaration, set()).add(fields)
    return definitions, visible, combinations
