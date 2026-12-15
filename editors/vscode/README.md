# Fortis for Visual Studio Code

[Fortis](https://fortis.picktech.co.uk) is a programming language built so that people can review the code that AI agents
write. This extension gives its `.ft` files:

- **highlighting**, with the HTML of `html` blocks and the Fortis inside `${...}`;
- **the checker's diagnostics** as you type, for the whole package, with the text you have not saved;
- **quick fixes**: a diagnostic's own correction, applied when you choose it;
- **formatting**, as `fortis fmt` does it, and the file's **outline**.

Diagnostics, quick fixes, formatting and the outline come from `fortis lsp`, so you need Fortis itself. If the `fortis` command is
not on your `PATH`, give its full path in the setting `fortis.path`, such as `~/fortis/bin/fortis`. That setting is yours:
a workspace cannot change it.

In a workspace you have not trusted, files are highlighted and nothing is started.

**Fortis: Restart the Language Server**, in the command palette, starts it again, after you build a new version for instance.
The Output panel's **Fortis** log says which command was started and why one could not be.

The guide's page, [Fortis in your editor](https://fortis.picktech.co.uk/docs/guide/editors.html), says more.
