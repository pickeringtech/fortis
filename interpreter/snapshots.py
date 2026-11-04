"""Snapshot assertions (LR 14, X-858 to X-861): `expect value matches snapshot "name"` compares a value's text with a
file the runner keeps, and `--update-snapshots` rewrites it. The mirror of `fortis-runtime/src/snapshot.rs`; the
shared case table `tests/cases/testing/snapshot_files.json` holds both to the same files and evidence.

A single file's snapshots are in `snapshots/` beside it, named `<file stem>.<name>.txt`; a package module's are in
the package's `tests/snapshots/`, named `<module>.<name>.txt` (X-860). A file holds the text in UTF-8 with `\\n` line
ends and one final newline. A missing file fails the test; it is never created implicitly."""
import os
import re

UPDATE_FLAG = '--update-snapshots'
DIFF_LIMIT = 50
CELL_LIMIT = 1_000_000
NAME = re.compile(r'[A-Za-z0-9][A-Za-z0-9._-]*')


def valid_name(name):
    """One or more ASCII letters, digits, `-`, `_` and `.`, beginning with a letter or digit (X-858)."""
    return NAME.fullmatch(name) is not None


class Store:
    """Where one module's snapshots are, and whether this run rewrites them."""
    def __init__(self, directory, shown, module, update=False):
        self.dir, self.shown, self.module, self.update = directory, shown, module, update

    @classmethod
    def for_file(cls, file, update=False):
        stem = os.path.splitext(os.path.basename(file))[0]
        return cls(os.path.join(os.path.dirname(file), 'snapshots'), 'snapshots', stem, update)

    @classmethod
    def for_package(cls, root, module, update=False):
        return cls(os.path.join(root, 'tests', 'snapshots'), 'tests/snapshots', module, update)

    def file_name(self, name):
        return f'{self.module}.{name}.txt'

    def check(self, name, text):
        """None when `text` matches snapshot `name` (or was written under `--update-snapshots`), else the evidence
        of the failed comparison, without the assertion's position."""
        file = self.file_name(name)
        path = os.path.join(self.dir, file)
        shown = f'{self.shown}/{file}'
        wanted = (text + '\n').encode('utf-8')
        try:
            with open(path, 'rb') as f:
                found = f.read()
        except FileNotFoundError:
            found = None
        except OSError:
            found = OSError
        if self.update:
            if found == wanted:
                return None
            try:
                os.makedirs(self.dir, exist_ok=True)
                with open(path, 'wb') as f:
                    f.write(wanted)
            except OSError:
                return evidence(f'cannot write snapshot {name}', name, shown)
            return None
        if found is None:
            return evidence(f'no snapshot {name}; run `fortis test {UPDATE_FLAG}`', name, shown)
        if found is OSError:
            return evidence(f'cannot read snapshot {name}', name, shown)
        stored = found.decode('utf-8', 'replace')
        if stored.endswith('\n'):
            stored = stored[:-1]
        if stored == text:
            return None
        return evidence(f'the text differs from snapshot {name}', name, shown, diff(stored, text))


def evidence(actual, name, shown, changes=None):
    out = dict(actual=actual, expected=f'snapshot {name}', snapshot=shown)
    if changes is not None:
        out['diff'] = changes
    return out


def diff(old, new):
    """`-N: line` for line N of the snapshot the value lacks, `+N: line` for line N of the value the snapshot lacks,
    in order: a common first and last run is skipped, the rest is a longest-common-subsequence diff, ties removing
    before adding; at most DIFF_LIMIT lines, then `... K more`."""
    a, b = old.split('\n'), new.split('\n')
    p = 0
    while p < len(a) and p < len(b) and a[p] == b[p]:
        p += 1
    s = 0
    while s < len(a) - p and s < len(b) - p and a[len(a) - 1 - s] == b[len(b) - 1 - s]:
        s += 1
    am, bm = a[p:len(a) - s], b[p:len(b) - s]
    n, m = len(am), len(bm)
    out = []
    removed = lambda i: f'-{p + i + 1}: {am[i]}'  # noqa: E731
    added = lambda j: f'+{p + j + 1}: {bm[j]}'  # noqa: E731
    if n * m > CELL_LIMIT:
        out = [removed(i) for i in range(n)] + [added(j) for j in range(m)]
    else:
        dp = [[0] * (m + 1) for _ in range(n + 1)]
        for i in range(n - 1, -1, -1):
            row, below = dp[i], dp[i + 1]
            for j in range(m - 1, -1, -1):
                row[j] = below[j + 1] + 1 if am[i] == bm[j] else max(below[j], row[j + 1])
        i = j = 0
        while i < n and j < m:
            if am[i] == bm[j]:
                i += 1
                j += 1
            elif dp[i + 1][j] >= dp[i][j + 1]:
                out.append(removed(i))
                i += 1
            else:
                out.append(added(j))
                j += 1
        out += [removed(k) for k in range(i, n)] + [added(k) for k in range(j, m)]
    if len(out) > DIFF_LIMIT:
        more = len(out) - DIFF_LIMIT
        out = out[:DIFF_LIMIT] + [f'... {more} more']
    return out
