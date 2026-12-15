# Fortis

This folder is a whole Fortis. Keep it together, put it anywhere, and run `bin/fortis`:

    bin/fortis --version
    bin/fortis run lib/fortis/examples/01_hello.ft

To type `fortis` alone, add this folder's `bin` to your `PATH`, or link `bin/fortis` from a folder that is on it.

- `fortis` needs Python 3.12 or later. `fortisc`, beside it, needs nothing.
- `fortis build`, which makes a native executable, also needs Rust (https://rustup.rs) and a C compiler.

To remove Fortis, delete this folder. If it was installed where you cannot write, your own cache of it is
`~/.cache/fortis`.

Start with the tour: https://fortis.picktech.co.uk/docs/guide/tour.html
