# skills: for coding agents

[fortis-code](fortis-code/SKILL.md) teaches a coding agent to read, check, fix and format Fortis with the language's
own tools, and where to find the rule or the fix it needs in [the agent reference](../docs/agent/README.md).

`bin/fortis skill install` links it into the agent command lines that look for skills (Claude Code, Codex and Grok);
`bin/fortis --help` gives its options. In a checkout of this repository it is linked already. A Fortis that you downloaded, from
v1.1.0, links it into the project that you run `fortis skill install` in.
