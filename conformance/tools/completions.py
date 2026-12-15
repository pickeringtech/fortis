"""`fortis completions bash|zsh|fish` (X-1373): a script that completes fortis's commands, their flags and the words some
flags take, and file names elsewhere, for one shell. Every script is made from COMMANDS, the one table of the commands that
bin/fortis dispatches (tests/python/release_check/test_completions.py holds the two together, so a new command cannot be
left out), and of their flags.

website/src/install.sh writes, where bash (with bash-completion) and fish find completions, a file that asks the `fortis` on
PATH for its script, so the completions are always those of the Fortis that runs; for zsh it prints the line to add."""
from __future__ import annotations

import sys

LINT = ("--format", "--lint-level", "--lint", "--api-baseline")
TEST = ("--test", "--case", "--cases", "--seed", "--budget", "--shrink-budget", "--replay", "--corpus", "--fuzz", "--coverage",
        "--coverage-min", "--coverage-out", "--update-snapshots", "--mutants", "--mutants-min", "--mutants-limit")

# command: (what it does, its flags), in the order of `fortis --help`
COMMANDS = {
    "new": ("start a package in a new folder", ("--web", "--format")),
    "check": ("static checks", (*LINT, "--watch", "--target")),
    "run": ("check, then run main", (*LINT, "--vm", "--no-check", "--tests", "--inventory", "--watch")),
    "test": ("check, then run the tests", (*LINT, "--no-check", "--watch", *TEST)),
    "build": ("build a native executable", (*LINT, "--out", "--emit-only")),
    "openapi": ("the OpenAPI document of a service", ("--application", "--out", "--check", "--format")),
    "lock": ("write or verify fortis.lock", ("--check", "--search", "--json", "--format")),
    "migrate": ("move a package to the next edition", ("--check", "--backends", "--format")),
    "view": ("read Fortis source", ("--decls", "--symbol", "--query", "--queries", "--card", "--json", "--architecture", "--review", "--spec", "--why")),
    "fmt": ("the canonical layout", ("--check", "--write", "--no-migrate", "--claims", "--layout")),
    "diff": ("the guarantee records of a change", ("--explain", "--format")),
    "review": ("the review view of a change", ("--explain", "--format")),
    "trace": ("feature tracing", ("--format",)),
    "doc": ("the package's reference documentation", ("--out", "--private", "--lint-level", "--format", "--model")),
    "agents": ("a package's briefing for AI agents, in AGENTS.md", ("--application", "--section", "--check", "--write", "--format")),
    "lsp": ("the language server", ()),
    "mcp": ("the read-only MCP server", ()),
    "effects": ("the effects of each function", ("--format",)),
    "metrics": ("what a service emits, and how to collect it; with no switch, the running service",
                ("--definitions", "--grafana", "--prometheus", "--collector", "--out", "--check", "--foreign", "--once", "--window",
                 "--interval", "--url", "--all", "--format")),
    "skill": ("install the fortis-code skill", ("--agent", "--scope")),
    "doctor": ("check what Fortis needs", ("--format",)),
    "completions": ("the completion script for a shell", ()),
    "upgrade": ("install the newest release", ("--check",)),
}
# the words a command takes first, and the words a flag takes
FIRST = {"skill": ("install",), "completions": ("bash", "zsh", "fish")}
VALUES = {"--format": ("json", "text"), "--section": ("summary", "commands", "routes", "boundaries", "jobs", "errors", "modules", "architecture", "metrics", "rules"), "--lint-level": ("baseline", "strict"), "--lint": ("no-local-mutation",),
          "--agent": ("claude", "codex", "grok", "all"), "--scope": ("project", "user"),
          "--backends": ("interpreter", "vm", "native", "interpreter,vm,native")}
EVERYWHERE = ("--help", "--version")
HEADER = "# fortis completions for {shell}: the output of `fortis completions {shell}`"


def bash() -> str:
    def cases(table, indent):
        return "".join(f"{indent}{key}) words=\"{' '.join(words)}\" ;;\n" for key, words in table.items())
    flags = {name: flags for name, (_, flags) in COMMANDS.items() if flags}
    return (f"{HEADER.format(shell='bash')}\n"
            "_fortis() {\n"
            "    local cur=${COMP_WORDS[COMP_CWORD]} prev=${COMP_WORDS[COMP_CWORD-1]} words=\n"
            "    COMPREPLY=()\n"
            "    if [ \"$COMP_CWORD\" -eq 1 ]; then\n"
            f"        words=\"{' '.join([*COMMANDS, *EVERYWHERE])}\"\n"
            "    else\n"
            "        case $prev in\n"
            f"{cases(VALUES, '            ')}"
            "        esac\n"
            "        if [ -z \"$words\" ]; then\n"
            "            case $cur in\n"
            "                -*)\n"
            "                    case ${COMP_WORDS[1]} in\n"
            f"{cases(flags, '                        ')}"
            "                    esac ;;\n"
            "                *)\n"
            "                    if [ \"$COMP_CWORD\" -eq 2 ]; then\n"
            "                        case ${COMP_WORDS[1]} in\n"
            f"{cases(FIRST, '                            ')}"
            "                        esac\n"
            "                    fi ;;\n"
            "            esac\n"
            "        fi\n"
            "    fi\n"
            "    [ -z \"$words\" ] || COMPREPLY=($(compgen -W \"$words\" -- \"$cur\"))\n"
            "}\n"
            "complete -o default -F _fortis fortis\n")


def quoted(text: str) -> str:
    return "'" + text.replace("'", "'\\''") + "'"


def zsh() -> str:
    described = " ".join(quoted(f"{name}:{what}") for name, (what, _) in COMMANDS.items())
    values = "".join(f"    {flag}) compadd -- {' '.join(words)}; return ;;\n" for flag, words in VALUES.items())
    flags = "".join(f"    {name}) flags=({' '.join(fl)}) ;;\n" for name, (_, fl) in COMMANDS.items() if fl)
    first = "".join(f"      {name}) compadd -- {' '.join(words)}; return ;;\n" for name, words in FIRST.items())
    return (f"#compdef fortis\n{HEADER.format(shell='zsh')}\n"
            "_fortis() {\n"
            "  if (( CURRENT == 2 )); then\n"
            f"    local -a commands=({described})\n"
            "    _describe -t commands 'fortis command' commands\n"
            f"    compadd -- {' '.join(EVERYWHERE)}\n"
            "    return\n"
            "  fi\n"
            "  case ${words[CURRENT-1]} in\n"
            f"{values}"
            "  esac\n"
            "  local -a flags\n"
            "  case ${words[2]} in\n"
            f"{flags}"
            "  esac\n"
            "  if [[ $PREFIX == -* ]]; then\n"
            "    compadd -- $flags\n"
            "    return\n"
            "  fi\n"
            "  if (( CURRENT == 3 )); then\n"
            "    case ${words[2]} in\n"
            f"{first}"
            "    esac\n"
            "  fi\n"
            "  _files\n"
            "}\n"
            "if [[ $funcstack[1] == _fortis ]]; then\n"
            "  _fortis \"$@\"\n"
            "elif (( $+functions[compdef] )); then\n"
            "  compdef _fortis fortis\n"
            "fi\n")


def fish() -> str:
    lines = [HEADER.format(shell="fish"), "complete -c fortis -f"]
    for name, (what, _) in COMMANDS.items():
        lines.append(f"complete -c fortis -n __fish_use_subcommand -a {name} -d {quoted(what)}")
    lines.append("complete -c fortis -n __fish_use_subcommand -l help -l version")
    for name, words in FIRST.items():
        lines.append(f"complete -c fortis -n {quoted('__fish_seen_subcommand_from ' + name)} -a {quoted(' '.join(words))}")
    with_files = [name for name in COMMANDS if name not in FIRST]
    lines.append(f"complete -c fortis -n {quoted('__fish_seen_subcommand_from ' + ' '.join(with_files))} -F")
    for name, (_, flags) in COMMANDS.items():
        for flag in flags:
            words = VALUES.get(flag)
            value = f" -x -a {quoted(' '.join(words))}" if words else ""
            lines.append(f"complete -c fortis -n {quoted('__fish_seen_subcommand_from ' + name)} -l {flag[2:]}{value}")
    return "\n".join(lines) + "\n"


SHELLS = {"bash": bash, "zsh": zsh, "fish": fish}


def main(argv) -> int:
    """`fortis completions bash|zsh|fish`."""
    if len(argv) != 1 or argv[0] not in SHELLS:
        sys.stderr.write("usage: fortis completions bash|zsh|fish\n")
        return 2
    sys.stdout.write(SHELLS[argv[0]]())
    return 0
