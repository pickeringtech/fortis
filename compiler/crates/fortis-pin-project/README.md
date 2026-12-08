# Pinned projection for the native runtime

This toolchain path crate compiles the unchanged, checksummed source of
[pin-project-lite 0.2.17](../../vendor/pin-project-lite-0.2.17/src/lib.rs).
It gives the native join tree safe pinned projections without heap allocation.
It has no dependencies, build script or generated source. Core native builds still
link only prebuilt toolchain path crates, as PROG-CMP-06 and X-930 require.

The upstream crate is already vendored and audited for the HTTP runtime. Its
[MIT](../../vendor/pin-project-lite-0.2.17/LICENSE-MIT) and
[Apache-2.0](../../vendor/pin-project-lite-0.2.17/LICENSE-APACHE) licences apply.
`conformance/tools/vendor_tree.py` verifies these source and licence bytes against
upstream checksums. The native join tests exercise the macro expansions under
`forbid(unsafe_code)`; the build tests retain the refusal of external dependencies
and build scripts in core programs.
