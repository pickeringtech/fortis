"""LR 4.1: fortis.lock and the compatibility set, byte-compatible with fortis-names.

Checking reads the production compiler, but never executes it. Only full pin verification
and lock writing query rustc. No command fetches packages or uses the network.

The toolchain's own pins are held within a compatibility set (LR 4.1, 4.8; the owner, 27 November 2026; X-1326): when
the lockfile's standard-library pin names a set of the same major version as this toolchain's (all of 1.x), a compiler
or standard-library digest that differs is a warning on `check`, `run` and `test`, and stays an error for
`lock --check` (pins `all`) and a release build, which is `fortisc build`'s.
"""
import contextlib
from dataclasses import dataclass
import hashlib
import os
from pathlib import Path
import subprocess
import stat
import tomllib

import characters
import diagnostics
import hostcmd
import project

ROOT = Path(__file__).resolve().parents[2]
FILE = 'fortis.lock'
SCHEMA = 'fortis.lock/v1'
MAX_LOCK_BYTES = 8 << 20
MAX_LOCK_LINES = 100_000


def record(code, message, rule, file, name, candidates=(), line=1):
    from resolve import rel
    # what a manifest or the lockfile quotes is written so that it can be seen (characters.visible; D-2035)
    return diagnostics.make(code, characters.visible(message), rule, rel(str(file)), line, 1,
                            {'name': name, 'candidates': list(candidates)})


def is_standard(name):
    return name == 'fortis' or name.startswith('fortis.')


def compatibility(text=None):
    if text is None:
        try:
            text = (ROOT / 'library/fortis/compatibility.yaml').read_text(encoding='utf-8')
        except OSError:
            text = ''
    name, packages, inside = '', {}, False
    if len(text.encode()) > 1 << 20:
        return name, packages
    for line in text.splitlines():
        body = line.split('#', 1)[0]
        if not body.strip():
            continue
        if not body.startswith(' '):
            inside = body.strip() == 'packages:'
            if body.startswith('set:'):
                name = body[4:].strip().strip('"')
        elif inside and ':' in body:
            k, v = body.strip().split(':', 1)
            packages[k.strip()] = v.strip().strip('"')
    return name, dict(sorted(packages.items()))


def check_standard(dep, version, manifest):
    name, packages = compatibility()
    if packages.get(dep) == version:
        return None
    if dep in packages:
        v = packages[dep]
        message = f'{dep} {version} is not in the compatibility set {name}, which has {dep} {v}: standard packages are tested only together within a set'
        candidates = [f'{dep}: "{v}"']
    else:
        message = f'{dep} is not a standard package of the compatibility set {name}'
        candidates = list(packages)
    return record('E-NAM-031', message, 'PLAT-01-01', manifest, dep, candidates)


def dir_digest(directory):
    directory = Path(directory)
    files = [(Path(p).relative_to(directory).as_posix(), Path(p))
             for p in project.package_files(directory)]
    h = hashlib.sha256()
    for rel, path in sorted(files):
        try:
            with project.open_regular(path) as stream:
                data = stream.read()
        except OSError as error:
            raise project.ManifestError(f"{directory}/project.yaml: cannot read package entry") from error
        h.update(rel.encode())
        h.update(b'\0')
        h.update(len(data).to_bytes(8, 'big'))
        h.update(data)
    return h.hexdigest()


def compiler_digest():
    try:
        # the executable's own bytes, by its name on this host: fortisc.exe on Windows (D-2218)
        data = Path(hostcmd.executable(ROOT / 'compiler/target/release/fortisc')).read_bytes()
    except OSError:
        data = b''
    with (ROOT / 'compiler/Cargo.toml').open('rb') as stream:
        version = tomllib.load(stream)['workspace']['package']['version']
    return f'fortisc {version} sha256:{hashlib.sha256(data).hexdigest()}'


# the compatibility set this toolchain's standard library belongs to (compatibility.yaml's `set`); fortis-names'
# `STDLIB_SET`
STDLIB_SET = '1.0'


def stdlib_digest():
    h = hashlib.sha256()
    for directory in ('library/fortis', 'reference/library', 'compiler/crates/fortis-native/src', 'compiler/crates/fortis-runtime/src'):
        h.update(directory.encode())
        h.update(dir_digest(ROOT / directory).encode())
    return f'fortis {STDLIB_SET} sha256:{h.hexdigest()}'


def pinned_set(stdlib):
    """The compatibility set a standard-library pin names (`fortis 1.0 sha256:…` names `1.0`), or None."""
    if not stdlib.startswith('fortis '):
        return None
    head, sep, digest = stdlib[len('fortis '):].partition(' ')
    return head if sep and head and digest.startswith('sha256:') else None


def same_compatibility_set(stdlib):
    """Whether a lockfile's standard-library pin names a set of this toolchain's major version (all of 1.x; X-1326)."""
    def major(s):
        m = s.split('.')[0]
        return m if m and m.isascii() and m.isdigit() else None
    pinned = pinned_set(stdlib)
    return pinned is not None and major(pinned) is not None and major(pinned) == major(STDLIB_SET)


def toolchain_warning():
    """What a toolchain pin's warning adds to its record's message (X-1326); fortis-names' `toolchain_warning`."""
    return (f"; the lockfile pins compatibility set {STDLIB_SET.split('.')[0]}.x, as this toolchain is, so this warns: "
            "`fortis lock --check` and a release build refuse it until `fortis lock` pins this toolchain")


def rust_digest():
    """The Rust that a build runs, as fortis-names' `rust_digest` asks for it: from the root that fortisc builds in, never from
    the project or the working directory, where rustup would run the compiler that a rust-toolchain.toml names (D-2430)."""
    try:
        result = subprocess.run(['rustc', '-vV'], capture_output=True, timeout=30, cwd=os.environ.get('FORTIS_ROOT') or ROOT)
    except (OSError, subprocess.TimeoutExpired):
        return 'none'
    if result.returncode:
        return 'none'
    text = result.stdout.decode('utf-8', errors='replace')
    release = next((s[9:] for s in text.splitlines() if s.startswith('release: ')), '?')
    return f'rustc {release} sha256:{hashlib.sha256(text.encode()).hexdigest()}'


@dataclass
class Lock:
    root: str
    compiler: str
    stdlib: str
    rust: str
    packages: dict

    def render(self):
        return (f'schema: {SCHEMA}\nroot: {self.root}\ncompiler: {self.compiler}\n'
                f'stdlib: {self.stdlib}\nrust: {self.rust}\npackages:\n' +
                ''.join(f'  {k}: sha256:{v}\n' for k, v in sorted(self.packages.items())))

    @classmethod
    def parse(cls, text):
        """The lockfile's text read (DEL-42): an error names its line, `line N: …` (load_records puts the record
        there). What a line, a blank and a character are is characters.py's one table (X-1298): a control character
        is refused at its line, and so is a key or a package written twice, never read first-wins or last-wins, as
        fortis-names' `Lock::parse` reads it."""
        lines = characters.lines(text)
        size = len(text.encode())
        if size > MAX_LOCK_BYTES or len(lines) > MAX_LOCK_LINES:
            raise ValueError(f'E-LIM-004: a lockfile of {size} bytes and {len(lines)} lines exceeds the budget of {MAX_LOCK_BYTES} bytes and {MAX_LOCK_LINES} lines')
        refused = characters.first_refused(text)
        if refused is not None:
            raise ValueError(f'line {refused[0]}: {characters.refused_message(refused[1], refused[2])}; a lockfile holds none')
        fields, packages, inside, sections = {}, {}, False, False
        for n, line in enumerate(lines, 1):
            if not characters.trim(line) or characters.trim_start(line).startswith('#'):
                continue
            if line.startswith('  '):
                if not inside:
                    raise ValueError(f'line {n}: an indented line outside `packages:`')
                if ':' not in line:
                    raise ValueError(f'line {n}: expected `name@version: sha256:digest`')
                key, digest = line[2:].split(':', 1)
                if not characters.trim(digest).startswith('sha256:'):
                    raise ValueError(f'line {n}: a package digest is `sha256:…`')
                key = characters.trim(key)
                if key in packages:
                    raise ValueError(f'line {n}: package `{key}` is pinned twice; a lockfile pins each package once')
                packages[key] = characters.trim(digest)[7:]
                continue
            if ':' not in line:
                raise ValueError(f'line {n}: expected `key: value`')
            key, value = line.split(':', 1)
            key = characters.trim(key)
            inside = key == 'packages'
            if key in fields or (inside and sections):
                raise ValueError(f'line {n}: duplicate key `{key}`; a lockfile names each key once')
            if inside:
                sections = True
            else:
                fields[key] = characters.trim(value)
        if fields.get('schema') != SCHEMA:
            raise ValueError(f'not a {SCHEMA} lockfile')
        for key in ('root', 'compiler', 'stdlib', 'rust'):
            if key not in fields:
                raise ValueError(f'the lockfile has no `{key}`')
        return cls(*(fields[k] for k in ('root', 'compiler', 'stdlib', 'rust')), packages)

    @classmethod
    def compute(cls, root_dir, search):
        from resolve import load_graph
        graph, records = load_graph(str(root_dir), str(search))
        root = graph[0]
        dependencies = {f"{dep}@{ver}" for p in graph for dep, ver in p.dependencies.items() if not is_standard(dep)}
        packages = {p.identity: dir_digest(p.dir) for p in graph if p.identity in dependencies}
        return cls(root.identity, compiler_digest(), stdlib_digest(), rust_digest(), packages), records

    def verify(self, root_dir, search, pins='in-process'):
        file = Path(root_dir) / FILE
        out = []

        def diverge(what, pinned, found):
            out.append(record('E-NAM-020', f'the lockfile disagrees with the manifests: {what} is {found}, the lockfile pins {pinned}', 'PROG-ARC-04', file, what, [pinned, found]))

        def differ(what, pinned, found):
            out.append(record('E-NAM-021', f'the digest of {what} differs from the lockfile: found {found}, pinned {pinned}', 'PROG-ARC-04', file, what, [pinned, found]))

        try:
            from resolve import load_graph
            graph, records = load_graph(str(root_dir), str(search))
            root = graph[0]
        except project.ManifestError as e:
            from resolve import manifest_record
            return [manifest_record(e, str(Path(root_dir) / 'project.yaml'))]
        if records:
            return records
        if root.identity != self.root:
            diverge('the root package', self.root, root.identity)
        if pins != 'packages':
            toolchain = [('the compiler', self.compiler, compiler_digest()), ('the standard library', self.stdlib, stdlib_digest())]
            if pins == 'all':
                toolchain.append(('the Rust toolchain', self.rust, rust_digest()))
            # within one compatibility set, a check, run or test warns at a toolchain the lockfile did not pin (X-1326)
            warns = pins == 'in-process' and same_compatibility_set(self.stdlib)
            for what, pinned, found in toolchain:
                if pinned != found:
                    differ(what, pinned, found)
                    if warns:
                        out[-1]['severity'] = 'warning'
                        out[-1]['message'] += toolchain_warning()
        resolved = {p.identity: p for p in graph}
        reached = set()
        for p in graph:
            for dep, ver in sorted(p.dependencies.items()):
                if is_standard(dep):
                    continue
                identity = f'{dep}@{ver}'
                if identity not in self.packages:
                    other = next((k for k in sorted(self.packages) if k.split('@')[0] == dep), 'nothing')
                    diverge(f'dependency {dep} of {p.identity}', other, identity)
                    continue
                if identity in reached:
                    continue
                reached.add(identity)
                found, pinned = dir_digest(resolved[identity].dir), self.packages[identity]
                if found != pinned:
                    differ(f'package {identity}', f'sha256:{pinned}', f'sha256:{found}')
        for identity in sorted(self.packages):
            if identity not in reached:
                diverge(f'package {identity}', identity, 'not a dependency of any manifest')
        return out


def is_pin(record):
    """Whether a lockfile's record is a pin: a digest that differs from the pinned one (E-NAM-021), or a resolution the
    manifests do not give (E-NAM-020, the lockfile disagreeing with them). A pin verifies the build, not the text, and
    stops no reading; a lockfile whose text cannot be read is no pin, and stops every reading (LR 4.2; X-1297, D-2039).
    fortis-names' `lock::is_pin` is this."""
    return record['code'] == 'E-NAM-021' or (record['code'] == 'E-NAM-020' and record['message'].startswith('the lockfile disagrees'))


# this process reads text, as `effects` does: its package sets leave a lockfile's pins out (`is_pin`), and keep every
# record of a lockfile that cannot be read (X-1297; D-2039; fortis-names' `lock::read_text_only`)
TEXT_ONLY = False


@contextlib.contextmanager
def text_only():
    """Reads text inside the `with`, and not after it: a later command of the same process has the pins' records again."""
    global TEXT_ONLY
    before, TEXT_ONLY = TEXT_ONLY, True
    try:
        yield
    finally:
        TEXT_ONLY = before


def load_records(root_dir, search, pins='in-process', required=False):
    file = Path(root_dir) / FILE
    if required:
        from resolve import load_graph, manifest_record
        try:
            _, records = load_graph(str(root_dir), str(search))
        except project.ManifestError as error:
            return [manifest_record(error, str(Path(root_dir) / 'project.yaml'))]
        if records:
            return records
    try:
        if not stat.S_ISREG(file.stat().st_mode):
            raise OSError('lock is not a regular file')
        text = file.read_bytes().decode('utf-8')
    except FileNotFoundError:
        if not required and not file.is_symlink():
            return []
        error = 'cannot read fortis.lock'
    except (OSError, UnicodeError):
        error = 'cannot read fortis.lock'
    else:
        try:
            lock = Lock.parse(text)
        except ValueError as e:
            error = str(e)
        else:
            return lock.verify(root_dir, search, pins)
    if error.startswith('E-LIM-004: '):
        message = error.split(': ', 1)[1]
        from resolve import rel
        return [diagnostics.make('E-LIM-004', message, 'PROG-SEC-01', rel(str(file)), 1, 1,
                                 {'budget': message.split('the budget of ', 1)[-1], 'operation': message.split(' exceeds', 1)[0]})]
    # a refusal of one line is at that line (X-1298)
    head = error.split(':', 1)[0]
    line = int(head[5:]) if head.startswith('line ') and head[5:].isdigit() and int(head[5:]) >= 1 else 1
    return [record('E-NAM-020', f'the lockfile cannot be read: {error}', 'PROG-ARC-04', file, FILE, line=line)]
