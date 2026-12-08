//! v0.9 S0: the commands v0.9's streams build are present. Each began as a stub that refused loudly (exit status
//! 2, "not built yet"); every one is now built and tested in its stream's own file: `diff` (G; tests/diff.rs),
//! `review` and `view --review` (V; tests/review.rs), `trace`, `view --spec` and `view --why` (T; src/trace.rs),
//! and `lsp` and `mcp` (P; tests/servers.rs). So the help names them all, and none is still called unbuilt.
use std::process::Command;

#[test]
fn help_names_the_new_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("--help").output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    for name in ["fortisc diff", "fortisc review", "fortisc trace", "fortisc lsp", "fortisc mcp", "--review", "--spec", "--why"] {
        assert!(text.contains(name), "{name}");
    }
    assert!(!text.contains("not built yet"), "a v0.9 command is still called unbuilt in fortisc --help");
}
