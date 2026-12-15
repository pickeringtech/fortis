# The OpenAPI 3.1 schemas, vendored

The gate validates every OpenAPI document that `fortis openapi` writes against the official schema of OpenAPI 3.1
documents (X-1409; Platform 4.4, PLAT-04-07 and PLAT-04-11), with the repository's own JSON Schema validator,
`conformance/tools/json_schema.py`, so that no check needs a download or a third-party library.
`conformance/tools/openapi_check.py` reads the files below from this folder, and refuses to start when a file's
SHA-256 differs from the one recorded here.

Each file is the bytes its URL served when it was vendored, unchanged (`.gitattributes` keeps git from changing
their line ends). The OpenAPI Initiative publishes a new iteration of the 3.1 schemas when it corrects them, under
a new date, for every 3.1.x document; these are the newest it listed at `https://spec.openapis.org/oas/` on
9 December 2026, which describe OpenAPI 3.1.1, the version Fortis pins. A document is validated against
`schema-base`, which applies the OpenAPI schema-object dialect to every Schema Object in it.

| File | URL | SHA-256 |
|---|---|---|
| `schema-base-2026-11-05.json` | `https://spec.openapis.org/oas/3.1/schema-base/2026-11-05` | `1256f323406523ca05f00f873c2d6425147c0e9e62905b2afd373756cd885228` |
| `schema-2026-11-05.json` | `https://spec.openapis.org/oas/3.1/schema/2026-11-05` | `4751a7777357b26b09a9a61b9addd08081de2e65cf80d3ae0df2b4cd931b2d7b` |
| `dialect-2024-11-10.json` | `https://spec.openapis.org/oas/3.1/dialect/2024-11-10` | `647f32dfff64949d5020a28ecd1af4ffeffb1e9c695f861a52255a8004e07460` |
| `meta-2024-11-10.json` | `https://spec.openapis.org/oas/3.1/meta/2024-11-10` | `80706a9a404affedbf84ac4dc1328c9ce0d2a00804cdfc4d95c0ddd0053121dd` |
| `json-schema-2020-12/schema.json` | `https://json-schema.org/draft/2020-12/schema` | `41da76f5afb7ce062d248f762463a92f7ca47e4e0f905b224ba6afeef91ded0f` |
| `json-schema-2020-12/meta/core.json` | `https://json-schema.org/draft/2020-12/meta/core` | `21f79d143fab1f180245c331e5657057045b36794d41fe151e6e4fed65035299` |
| `json-schema-2020-12/meta/applicator.json` | `https://json-schema.org/draft/2020-12/meta/applicator` | `bf273b26f9f735b93ece78f2b61b36676e1d122ce78ab37ad5a2e45dfa1ca2b1` |
| `json-schema-2020-12/meta/unevaluated.json` | `https://json-schema.org/draft/2020-12/meta/unevaluated` | `fc99f32188da41689a9382af174dd42e8b255e4374965c157b8286556b4ab2bc` |
| `json-schema-2020-12/meta/validation.json` | `https://json-schema.org/draft/2020-12/meta/validation` | `e921c5b79264d3689af01c1af1ffdf692e09f1c45df90a0f08eb7288c9acdeab` |
| `json-schema-2020-12/meta/meta-data.json` | `https://json-schema.org/draft/2020-12/meta/meta-data` | `c664d438a84d58889c8edecd248ce2f945a4bc0e3b087323b11303dc136abfbe` |
| `json-schema-2020-12/meta/format-annotation.json` | `https://json-schema.org/draft/2020-12/meta/format-annotation` | `5c79404f831dd905c0f40fefac7c6f3e51bf3729b4a876a5c2020178d97f3bcc` |
| `json-schema-2020-12/meta/content.json` | `https://json-schema.org/draft/2020-12/meta/content` | `a10456605b2b5bb12a1b4dcfc0300f02f54d3e8bb3646bed7724583866627682` |

## Licences

The OpenAPI schemas are the OpenAPI Initiative's, under the Apache License 2.0 ([LICENSE-OpenAPI.txt](LICENSE-OpenAPI.txt),
the licence of `https://github.com/OAI/OpenAPI-Specification`). The JSON Schema meta-schemas are the JSON Schema
Specification Authors', under the BSD 3-Clause licence or the Academic Free License 3.0
([json-schema-2020-12/LICENSE.txt](json-schema-2020-12/LICENSE.txt), the licence of
`https://github.com/json-schema-org/json-schema-spec`); Fortis takes them under the BSD 3-Clause licence.

## Updating

To take a newer iteration: download each file from its URL into this folder under its new name, write its URL
and `sha256sum` here, update `SCHEMA_BASE` in `conformance/tools/openapi_check.py`, and run
`python3 -I conformance/tools/openapi_check.py --documents-only` and the unit tests
(`tests/python/json_wire/test_json_schema.py`, `tests/python/http_kit/test_openapi_check.py`). The check reads the
table above, so a file it does not list is not loaded.
