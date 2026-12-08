# telemetry: the Telemetry kit's reference pipeline, in Python

A program's observations leave it as records, after its privacy policy has been applied. This is the process that
receives them: it validates and archives them, aggregates them by a telemetry plan written in YAML, and recovers,
replays and exports them (section 6 of the [Platform Specification](../docs/Fortis_Platform_Specification.md)).

`python3 -m telemetry`, from the repository's root, lists its commands. `pipeline.py` is the pipeline, `plan.py` reads
and checks a plan, `registry.py` holds the schemas that programs declare, and `disk.py` writes durably.

`conformance/tools/telemetry_check.py` is its check, and `conformance/telemetry` its programs and plans. The
OpenTelemetry export that a running service has built in is not here: it is in
[interpreter/](../interpreter/README.md) and, in Rust, in [compiler/](../compiler/README.md).
