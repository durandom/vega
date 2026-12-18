---
name: vega-config
description: Shows, diffs and applies the coding agents', herdr-app's and dcg's config that vega owns (instructions, output styles, settings, hooks, global skills, herdr-app config, dcg config and packs), rendered from repo defaults or local overrides in ~/.config/vega/config. Use when these instructions, hooks or configs drift, to change them, or to check what a deploy would write.
---

# vega config: agent, herdr-app and dcg config from one source

```
vega config                  # per unit: target, ownership, state; local sources
vega config diff [UNIT...]   # what apply would change, as unified diffs
vega config apply [UNIT...]  # write; refuses units chezmoi still manages
vega config print UNIT       # the rendered file of a single-file unit
vega config init SOURCE      # copy a repo default to ~/.config/vega/config/ to edit it
vega config check            # dcg version and per-agent guard registration
vega config infra            # the infra vega needs: required/optional, state, next step
```

- `vega config` lists units; groups: `instructions`, `hooks`, `statusline`, `herdr-app`.
- `statusline` (`claude.statusline`, `agy.statusline`, `pi.statusline`, `codex.statusline`):
  built-in `vega statusline`, Pi `setFooter` extension, Codex `[tui].status_line`.
- `mise run install-dcg` installs pinned dcg 0.16.0 (rolls back on strict doctor failure).
- `pi.hooks`: pi state telemetry; `pi.dcg` (`hooks`): `~/.pi/agent/extensions/dcg-guard.ts`; restart pi.
  `claude.settings` and `codex.hooks` merge dcg PreToolUse from `dcg/hook.json`.
- Guards need `~/.local/bin/dcg`; absent binaries remove managed guards. Bootstrap:
  `mise run install-dcg -- --configure-hooks` (`claude.dcg` preserves preferences).
- `dcg.config` and `dcg.packs` replace config.toml and YAML packs (`allowlist.toml` stays user-owned).
- `~/.config/vega/config/` overrides `config/` at the same relative path; writes keep `<file>.vega-bak`.
- Instructions: Claude/pi use role, interaction, reasoning, determinism, token-efficiency, vega; Codex uses git-commits, vega.
  All append optional `$XDG_CONFIG_HOME/vega/instructions/estate.md` (normally `~/.config/vega/instructions/estate.md`).
  Dotfiles owns this local source; absent means omitted, with no shipped default.
- Shared JSON/TOML is key-merged; seeded preferences preserve local edits until source changes.
- `claude.hooks` installs/enables `vega-hooks@vega-local` via Claude CLI before removing legacy hooks.
- `managed (chezmoi)`: dotfiles still own the target; apply leaves it alone.
- `vega deploy apply` applies all units; `install-cli.sh` applies `hooks` only.
- Apply retains 256 redacted events in `$XDG_STATE_HOME/vega/config-evidence.json` (never values).
- `infra`: 50k deps warning (`mise run target-sweep`), BatchMode Git SSH auth.
  `--fleet`: auth on hc machines and registry-name checks; failures exit 1.
  Name fix: `hc machine rename <old> <host>`; SSH setup: docs/design/ssh-agent.md.
- Apply `herdr-app` together: checked mods precede layout. Decisions open the inbox;
  status or scale reopens it.

Service endpoints are explicit local config, outside the rendered config units.
NATS needs `VEGA_NATS_URL` or `vega/nats.url`; Dolt needs `VEGA_BD_REMOTE` or
`vega/bd.remote`, and database creation also needs `VEGA_BD_SQL` or `vega/bd.sql`.
Files are first-line values under `$XDG_CONFIG_HOME` (normally `~/.config`);
environment overrides win. A tailnet alone does not configure either service.
Janitor embeddings similarly need `VEGA_JANITOR_EMBED_ENDPOINT` or
`vega/janitor-embed.url`. Preserve host endpoints when upgrading.

`vegad-start` checks login service installation; `vega post relay status` reports runtime.
