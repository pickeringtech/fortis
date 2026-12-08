# v0.6 package review regressions

`python3 -I conformance/lock/review_check.py` copies these fixtures to a temporary directory, writes fresh locks
with both commands and compares complete records. `lock_check.py` runs it too. Every subprocess has a deadline.

The app/dep and work/app@1.0.0 packages are copied from the integrator's round-one probes. The case table supplies
nested and hidden digest inputs, invalid byte names (generated in the temporary directory), and a path containing
parent components. The harness also tests transitive identity conflicts, legal same-directory cycles, and the
existing caps.minter consumer before and after formatting. Executable cases run on all three backends.

Before the fixes on 0c2399ef9, a changed nested dependency printed 99 on all three backends while both checks and
both lock verifiers succeeded. The self-dependency printed the root's 2 while pinning the sibling returning 1.
Python lock crashed on the invalid byte name and Python check exited 2, while Rust accepted both. Rust kept the
parent path components. Formatting caps.minter removed export and its Host.capabilities call. The new Python
regression units failed three assertions and the Rust regression units failed four before the fixes.

`python3 -I conformance/lock/regenerate.py` regenerates every tracked lock with both writers, asserts identical
bytes, then applies the deliberate missing-pin and wrong-digest mutations of lock.manifest and lock.digest.
