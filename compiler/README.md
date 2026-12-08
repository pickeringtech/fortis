# compiler: the production toolchain, in Rust

`make` at the repository's root (`cargo build --release --manifest-path compiler/Cargo.toml`) builds `fortisc` into `compiler/target/release/`, offline.
The crates of `crates/`, in the order a program meets them:

| Crates | What they do |
|---|---|
| `fortis-syntax`, `fortis-names`, `fortis-di`, `fortis-types` | lex and parse, resolve packages and names, elaborate the kits' heads, and check |
| `fortis-diag` | the records every part reports with |
| `fortis-mir`, `fortis-validate` | build the typed IR that every backend reads, and validate it |
| `fortis-vm` | run it on the development VM |
| `fortis-lower`, `fortis-native` | turn it into safe Rust for a native executable, and the runtime that links with it |
| `fortis-runtime` | what the VM and native code share: numbers, text, failures, HTTP and SQLite |
| `fortis-fmt`, `fortis-view`, `fortis-trace`, `fortis-lsp`, `fortis-mcp` | the tools: format, read and review, trace features, and serve editors and agents |
| `fortisc` | the command itself |

`query-db/` answers the editor's questions without checking everything again. `vendor/` holds the third-party crates.
`experimental-lowering/` is the first lowering to Rust, in Python, kept for the checks that use it. The tests are in
each crate, and [CONTRIBUTING.md](../CONTRIBUTING.md#check-your-change) says how to run them.
