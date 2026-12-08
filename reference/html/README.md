# HTML character references

`entities.json` is generated from Python's standard-library `html.entities.html5`,
the HTML5 named-character-reference table including legacy names without a semicolon.
The Rust verifier uses this table so it decodes the same literal text as Python's
`html.unescape`. Regenerate it with:

```sh
python3 -I conformance/tools/html_entities.py --write
```

The HTML binding's unit tests compare the generated table with its source. The
runtime receives core string expressions, so it needs no HTML entity table.
