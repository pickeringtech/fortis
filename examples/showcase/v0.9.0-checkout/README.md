# Checkout: reviewing a change and tracing a feature

The v0.9 example is a small package, `checkout/`, and `before/`, the same package before its last change. The
package prices a cart, takes a discount off and prints a receipt. Its manifest names a spec directory and one
feature, and its code and tests link to the spec's items:

| Path | Role |
|---|---|
| `checkout/project.yaml` | The manifest, with `specs: [specs]` and the feature `checkout`, implemented by the module `orders`. |
| `checkout/specs/checkout.md` | The spec: four items, `CHK-01` to `CHK-04`, each a heading whose first word is its ID. |
| `checkout/src/orders.ft` | Lines, totals, the discount and placing an order; each declaration's comment names the items it implements. |
| `checkout/tests/orders.ft` | Tests, each naming the items it verifies. |
| `checkout/src/main.ft` | Places one order. |
| `before/` | The package before the change that refused an empty cart (`CHK-03`), printed the receipt (`CHK-04`) and let a discount take the whole price. |

The two versions sit side by side so that `fortis review before checkout` compares just the two packages (D-1738).
[Work at scale](../../../docs/guide/scale.md) walks through the change, the trace and the editor and agent servers.
From this directory, with `fortis` on your `PATH` (from the repository root it is `bin/fortis`):

```sh
fortis check checkout
fortis test checkout
fortis run checkout
fortis run --vm checkout
fortis diff before checkout
fortis review before checkout --explain
fortis trace before/
fortis trace checkout/
fortis view --spec CHK-03 checkout/
fortis view --why checkout/src/orders.ft:44
```

`main` prints the bytes pinned in `checkout.stdout`, on every backend:

```text
receipt: 774 pence due
paid 774
```

From the repository root, `timeout 30m python3 -I examples/showcase/v0.9.0-checkout/check.py` checks both versions
on both checkers, runs `main` on the interpreter, the VM and native code, runs each command of `transcript.txt` and
compares its output (the terminal's text, without colour), compares `fortis review HEAD` in a scratch git
repository holding `before/` with the two-directory review, drives an MCP session over the package, and requires
the guide to show the package's files and every transcript output exactly. `--backends interpreter,vm` leaves out
the native build. `--update` rewrites `transcript.txt` from the tools; read the difference before you commit it.
The gate's showcase step runs `check.py` and the package's tests on every backend. Work files go under
`build/showcase/checkout/`.
