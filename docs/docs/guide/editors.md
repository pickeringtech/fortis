# Fortis in your editor

<!-- covers: LR 4.1 -->
*Human mode. Agent mode: [the language server, by rule](../agent/scale.md#language-server). Source of truth: the
[Platform Specification](../Fortis_Platform_Specification.md), section 11.4.*

Fortis tells you what is wrong with a program in records, each with its place and often with its correction. In your
editor those records appear where you type, a correction is a quick fix, and your code has the colours it has in this
guide. The [editors folder](../../editors/) has what each editor needs:

| Editor | Diagnostics, quick fixes, formatting, outline | Colours | Tried with |
|---|---|---|---|
| [Visual Studio Code](#visual-studio-code) | yes | yes | 1.147 |
| [Neovim](#neovim), 0.11 or later | yes | yes | 0.12.6 |
| [Helix](#helix) | yes | no | 25.07.1 |
| [Vim](#vim) | with a client you add | yes | 9.2, its colours only |
| [Another editor](#another-editor) | if it speaks the Language Server Protocol | no | none |

"Tried" means that a file with a fault was opened in that version, and the diagnostic, its quick fix and formatting were
seen to work.

## Before you start

<!-- no-citation: the tools on your machine -->
Your editor runs `fortis lsp`, so `fortis` must be built and on your `PATH`. With a checkout in `~/fortis`, that is `make` there,
and this line in your shell's start-up file:

```sh
export PATH="$HOME/fortis/bin:$PATH"
```

The pages below write `~/fortis` for your checkout.

## Visual Studio Code

<!-- no-citation: an editor's set-up -->
The extension is in the checkout, and not in the Marketplace. Pack it into one file and install that:

```sh
cd ~/fortis
python3 -I editors/build.py --vsix
code --install-extension build/fortis.vsix
```

It needs no other package. Open a `.ft` file, and the checker's records are in the editor and in the Problems panel, for every
file of the package. The light bulb on a record offers its correction, and **Format Document** lays the file out as `fortis fmt`
does. To format each time you save, put this in your settings:

```json
{
  "[fortis]": { "editor.formatOnSave": true }
}
```

Three things to know:

- **If `fortis` is not on your `PATH`**, set `fortis.path` to its full path, such as `~/fortis/bin/fortis`. Only your own settings can
  do that: a folder that you open cannot say which program runs.
- **In a folder you have not trusted**, files have their colours and nothing is started. Trust the folder, and the checks begin.
- **After you build a new version of Fortis**, run **Fortis: Restart the Language Server** from the command palette. After a
  `git pull`, pack and install the extension again too.

## Neovim

<!-- no-citation: an editor's set-up -->
Neovim 0.11 and later have a client of their own. Put this in `init.lua`:

```lua
vim.opt.runtimepath:append("~/fortis/editors/vim")
vim.lsp.enable("fortis")
```

The first line gives `.ft` files their type, colours and indentation, and tells Neovim what to run. The second turns the
checks on. `]d` goes to the next record, `<C-W>d` shows it in full and `gra` offers its correction. Neovim marks a record's line
and leaves its words out; to see them beside the code, and to format each time you save, add:

```lua
vim.diagnostic.config({ virtual_text = true })
vim.api.nvim_create_autocmd("BufWritePre", { pattern = "*.ft", callback = function() vim.lsp.buf.format({ timeout_ms = 5000 }) end })
```

## Helix

<!-- no-citation: an editor's set-up -->
Add this to `languages.toml` in Helix's configuration folder, which is `~/.config/helix` on Linux and macOS. It is the checkout's
[`editors/helix/languages.toml`](../../editors/helix/languages.toml):

```toml
[language-server.fortis]
command = "fortis"
args = ["lsp"]

[[language]]
name = "fortis"
scope = "source.fortis"
file-types = ["ft"]
roots = ["project.yaml"]
comment-token = "//"
indent = { tab-width = 2, unit = "  " }
language-servers = ["fortis"]
```

`]d` goes to the next record, `space a` offers its correction, and `:format` lays the file out. Add `auto-format = true` to the
language to do that each time you save. The code has no colours: Helix takes them from a Tree-sitter grammar, and Fortis does not
have one yet.

## Vim

<!-- no-citation: an editor's set-up -->
The same folder gives Vim the file type, the colours and the indentation. In your `vimrc`, before the lines that turn file types and
syntax on:

```text
set runtimepath+=~/fortis/editors/vim
filetype plugin indent on
syntax on
```

Vim has no client for a language server. If you use a plugin that is one, give it the command `fortis lsp` for the file type
`fortis`.

## Another editor

Any editor with a client for the Language Server Protocol can run the server. It needs four facts: the command is
`fortis lsp`, over standard input and output; the files are `*.ft`; the language is called `fortis`; and the folder of a package is the
one that holds `project.yaml` (LR 4.1).

Emacs, Sublime Text, Zed and the JetBrains editors have not been tried. Zed takes a new language only from an extension with a
Tree-sitter grammar, so a setting is not enough there.

## What the checks see

Your editor shows what `fortis check` prints for the same text (Platform 11.4):

- **The whole package is checked**, with the text you have not saved. Rename a function in one file, and the files that call it
  say so before you save anything.
- **A file that is in no package is checked alone.** So is one in a package's folder but outside its `src/` and `tests/` (LR 4.2).
- **The records come when the check is done.** Opening the first file of a package checks all of it, which is at once in a small
  package and takes a second or two in one like the [ledger](../../examples/apps/ledger), with its 17 modules. After that, a
  change is checked again only as far as it can reach, and formatting a file types no more than that file, so in the ledger each
  takes a fraction of a second. Formatting reads the other files from disk, as `fortis fmt` does, so while one of them has changes
  you have not saved, it checks the whole package first.
- **A quick fix is the record's own correction.** Nothing is applied until you choose it.
- **Formatting leaves a file that does not parse as it is.**
- **A new file is checked once it has a name.** Visual Studio Code's untitled files are not.
- **A file that begins with a byte-order mark is refused** (LR 3.1), though your editor hides the mark: save it as UTF-8 without one.

Files that another program writes, such as a branch you switch to, are read again at once in Visual Studio Code, and the next time you
save in the others. Hover text and going to a definition are given on a coerced parameter only (LR 8.5): the hover shows the
type its body sees, its coercion, what callers pass and how the coercion fails, and going to the definition opens the coercion.

The colours come from the tables that colour this guide, and an editor knows less than the guide does: it reads the characters near
a name, and not the whole program. So a variant written without its enum, such as `Open`, has a type's colour in a call and a
constant's in a `match`.

## When nothing happens

<!-- no-citation: an editor's set-up -->
Run `fortis lsp` in a terminal. A server that works prints nothing and waits: end it with Ctrl+D. One that cannot start says why,
for instance that Fortis is not built yet. Then ask your editor:

| Editor | Where it says what it started |
|---|---|
| Visual Studio Code | the Output panel, **Fortis** |
| Neovim | `:checkhealth vim.lsp` |
| Helix | `hx --health fortis`, and `:log-open` |

## Agents

An agent needs no editor. It runs `fortis check --format json` and reads the records, or its host calls `fortis mcp`, which gives
the same check as a tool (Platform 11.4): see [Agents](scale.md#agents-fortis-mcp).
