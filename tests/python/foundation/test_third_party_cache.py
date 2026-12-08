"""The release workflow's cache holds third-party crates alone: Fortis's own are compiled in every run (X-1350)."""
import importlib.util
import os
from pathlib import Path
import re
import tempfile
import unittest

from support import ROOT

SCRIPT = ROOT / ".github" / "scripts" / "third_party_cache.py"
if not SCRIPT.exists():
    raise unittest.SkipTest("the workflows' scripts are not in this checkout")
spec = importlib.util.spec_from_file_location("third_party_cache", SCRIPT)
cache = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cache)

LOCK = '''version = 4

[[package]]
name = "fortisc"
version = "1.0.0"

[[package]]
name = "pki-types"
version = "1.2.3"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"

[[package]]
name = "ring"
version = "0.17.14"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"

[[package]]
name = "shared"
version = "1.0.0"

[[package]]
name = "shared"
version = "2.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "00"
'''


class ThirdPartyCache(unittest.TestCase):
    def tree(self, top, files):
        for f in files:
            p = Path(top, f)
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text("x", encoding="utf-8", newline="")

    def left(self, top):
        return sorted(Path(b, f).relative_to(top).as_posix() for b, _, fs in os.walk(top) for f in fs)

    def test_a_registry_package_is_third_party_and_an_ambiguous_name_is_not(self):
        self.assertEqual(cache.third_party(LOCK), {"pki-types", "ring"})

    def test_only_third_party_entries_stay(self):
        keep = ["release/.fingerprint/ring-aa/lib-ring", "release/.fingerprint/ring-aa/lib-ring.json",
                "release/.fingerprint/ring-bb/build-script-build-script-build", "release/.fingerprint/pki-types-cc/lib-rustls_pki_types",
                "release/build/ring-dd/out/libring_core.a", "release/deps/libring-11.rlib", "release/deps/libring-11.rmeta", "release/deps/ring-11.d",
                "release/deps/librustls_pki_types-22.rlib"]
        drop = ["release/fortisc", "release/libfortis_mir.rlib", "release/.fingerprint/fortisc-ee/bin-fortisc", "release/.fingerprint/shared-ff/lib-shared",
                "release/.fingerprint/fortis-new-crate-00/lib-fortis_new_crate", "release/build/fortisc-99/output", "release/deps/fortisc-33",
                "release/deps/libfortis_new_crate-44.rlib", "release/deps/ringer-55", "release/examples/e-66", "release/incremental/fortisc-77/s",
                "release/deps/libshared-88.rlib"]
        with tempfile.TemporaryDirectory(dir=ROOT / "build") as top:
            # target/faults/release is a target directory of its own below compiler/target
            self.tree(top, keep + drop + ["faults/" + f for f in keep + drop] + ["CACHEDIR.TAG"])
            theirs = cache.third_party(LOCK)
            for mode in list(cache.modes(top)):
                cache.prune(mode, theirs)
            self.assertEqual(self.left(top), sorted(keep + ["faults/" + f for f in keep] + ["CACHEDIR.TAG"]))

    def test_no_crate_of_the_workspace_is_third_party(self):
        lock = (ROOT / "compiler" / "Cargo.lock").read_text(encoding="utf-8")
        theirs = cache.third_party(lock)
        self.assertFalse([n for n in theirs if n.startswith("fortis")])
        vendored = {re.match(r"(.+?)-\d", p.name).group(1) for p in (ROOT / "compiler" / "vendor").iterdir() if p.is_dir()}
        self.assertLessEqual(theirs, vendored)


if __name__ == "__main__":
    unittest.main()
