"""Reviewed, reproducible departures from published crates for SQLite (X-975).

The manifest disables libsqlite3-sys defaults that Cargo feature unification otherwise keeps enabled.
The build script guards system probing when its optional crates are disabled. SQLite C is unmodified.
Original hashes pin the reviewed published inputs; verification reverses exactly
these changes and checks those hashes. No blanket exemption for modified vendor files.
"""
import hashlib
import json
from pathlib import Path

MANIFEST_OLD = 'version = "0.39.0"\n'
MANIFEST_NEW = MANIFEST_OLD + 'default-features = false\n'
LINKED_OLD = "mod build_linked {"
LINKED_NEW = """#[cfg(not(all(feature = "pkg-config", feature = "vcpkg")))]
mod build_linked {
    pub fn main(_out_dir: &str, _out_path: &std::path::Path) {
        panic!("Fortis builds bundled SQLite only; system SQLite probing is disabled");
    }
}

#[cfg(all(feature = "pkg-config", feature = "vcpkg"))]
mod build_linked {"""
PATCHES = {
    ('libsqlite3-sys', '0.39.1', 'build.rs'): ('769b31370a41aa722e1d5a530012432c985bb142eab34d095481ffd1a3436e1b', LINKED_OLD, LINKED_NEW, 1),
    ('rusqlite', '0.41.1', 'Cargo.toml'): ('8a18d2cfc64f75140c5d23633bbd2bbbc77d719a0c3d844f8929cd6bc319f9ed', MANIFEST_OLD, MANIFEST_NEW, 2),
}


def verify(name, version, path, data):
    patch = PATCHES.get((name, version, path))
    if patch is None:
        return True
    digest, old, new, count = patch
    return data.count(new) == count and hashlib.sha256(data.replace(new, old, count).encode()).hexdigest() == digest


def apply(vendor):
    for (name, version, path), (digest, old, new, count) in PATCHES.items():
        root = Path(vendor) / f'{name}-{version}'
        file = root / path
        data = file.read_text(encoding='utf-8')
        if not verify(name, version, path, data):
            if hashlib.sha256(data.encode()).hexdigest() != digest or data.count(old) != count:
                raise ValueError(f'{file}: not the reviewed published input')
            file.write_text(data.replace(old, new, count), encoding='utf-8', newline='')
        sums_file = root / '.cargo-checksum.json'
        sums = json.loads(sums_file.read_text(encoding='utf-8'))
        sums['files'][path] = hashlib.sha256(file.read_bytes()).hexdigest()
        sums_file.write_text(json.dumps(sums, sort_keys=True), encoding='utf-8', newline='')
