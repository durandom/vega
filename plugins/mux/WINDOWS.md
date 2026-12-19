---
name: vega-mux
description: Prepares native Windows Codex and Claude launches and saves their lineage. Use when a Unix coordinator spawns to a Windows hc machine.
---

# Native Windows target

Use `vega mux spawn <name> --machine <host> --kind codex|claude --cwd 'G:/src/repo'`
on a Unix coordinator. It selects policy/model and launches direct argv through hc.
This target supplies `prepare` and internal `record-spawn`; see `--help`.
UI clients can also use `ls --json` (typed inventory and vegad snapshot path),
`run --json [--keep] [--tab] [--meta KEY=VALUE] -- [argv…]`, and `kill <target>`.
Use `run --tab` for a standalone program in the running local herdr-app.
A placement warning leaves the program running. Native harness .exe files
must be on the target hc PATH. Worktrees and app lifecycle commands are
unsupported. Trust and permission dialogs stay with the user.

The host declaration is `$XDG_CONFIG_HOME/vega/mux.toml` with `backend = "hc"`.
Without a file, hc remains the default. `VEGA_MUX` is an isolated-test selector
and must agree with the declaration. Declared Rex operations are not implemented yet.
