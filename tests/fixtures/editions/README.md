# The two-edition fixture (X-1245)

Edition 2 exists only for the tests. Both checkers register it in their unit tests, and a test that runs the
toolchain as a process sets `FORTIS_TEST_EDITION=2`. It retires one form: `export` on the entry module's `main`.

- `edition2.app` states edition 2 and depends on `edition1.tool`, which states edition 1 and whose own entry module
  keeps an exported `main`. Each module is judged by its own package's edition, so the set checks, and it runs on
  the interpreter, the VM and native code, printing `edition 2!`.
- `edition2.retired` states edition 2 and exports its entry `main`: `E-NAM-001` at the `export` on line 4.
- `fortis migrate` and `fortisc migrate` move a copy of `edition1.tool` from edition 1 to edition 2.

Without `FORTIS_TEST_EDITION=2`, both packages that state edition 2 are refused at their manifests.
