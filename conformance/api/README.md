# API and lint command conformance

`python3 -I conformance/tools/api_check.py --json` runs both checker commands. A fixture has old.ft and new.ft;
expect.json can instead select old/new package paths and command arguments. `{old}` supplies the baseline path.

A new source marks each expected warning with `// expect: CODE`; repeated codes expect separate records on that
line. Both versions must type-check without options. The requested warnings must have identical complete records,
valid diagnostic schemas and exit status zero on both commands. The runner covers weakened claims, named and
imported contracts, strict unwritten claims, opted-in local mutation, single-module selection and dependency
exclusion (LR 11.2, 11.3; X-807).
