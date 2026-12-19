---
name: vega-deploy
description: Shows which vega commit each saved SSH machine runs. Builds and installs pushed branches on those machines. Use when asked to deploy, update or roll out vega, or to check a machine's version.
---

# vega deploy

`vega deploy` reads the fleet from `hc machine ls` and shows architecture, deployed
commit, vega version and vegad status. A `stale` relay runs an older binary.
Status always compares with pushed `main`.

- `vega deploy pause|unpause <machine>` skips or restores a powered-down machine locally.
- `vega deploy apply <machine>|--all` builds on the target over SSH. Push first.
  It fetches and fast-forwards `main` or the branch selected with `--from-branch <branch>`.
  A fresh host clones that branch. Divergent branches fail before install.
- The target stays on the selected branch. Deploy again without the flag to return
  to `main`. While no checkout has main checked out, vegad skips its fast-forward.
- After `scripts/install-cli.sh`, this host's `~/.config/vega/config/` replaces the
  target overrides, including deletions. A local `[symbols]` replaces only that
  section of the target's `theme.toml`. Other theme settings stay local.
  A missing source section leaves the target alone. Invalid source symbols
  stop deployment before installation. If a target merge fails, deploy still
  applies config and checks the relay before reporting the error. Check both
  theme files before retrying.
- `vega config apply` leaves chezmoi units alone. A unit failure appears in the
  config summary without failing deployment. `config_evidence` lists redacted
  events from both phases. Each target keeps 256 results in
  `$XDG_STATE_HOME/vega/config-evidence.json`. These include timestamps and key
  operations. Before and after states show presence only. See `vega skills config`.
- vegad picks up its new binary. The installer restarts a stale relay after
  15 seconds. Deploy starts a stopped relay. A new machine needs `vega post keygen`
  and `vega post relay install` once. Replies travel through `vega post`.

Status shows command transports as unsupported without contacting them. Apply
skips via machines with a warning and reports zero deployments for a via-only
selection. Corporate or inbox-only hosts cannot deploy to private hosts.
Deploy never adds a machine or changes its transport.
