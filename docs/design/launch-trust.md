# Folder and hook trust at launch

`crates/vega-herdr/src/launch.rs` prepares trust before Claude or Codex starts.
Local spawn, resume and gate reviewers use the same preparation; remote hc spawns
run it on the target host through `vega-mux prepare`. No agent answers a trust dialog.

## Host-local checkout roots

The Slayer may authorize their own checkout roots in
`$XDG_CONFIG_HOME/vega/trust.toml` (default `~/.config/vega/trust.toml`):

```toml
roots = ["~/src/durandom", "~/src/b4mad-technologies"]
```

This is host-local policy. Dotfiles may deploy it; a repository does not supply it.
Roots must be existing absolute directories, with `~` or `~/` optionally expanded
against the launch host's home. Vega canonicalizes both roots and the git toplevel
and compares path components: a sibling prefix or symlink out of a root does not
match. The toplevel itself must lie under a root; trust inherited from a main
checkout does not authorize new approvals for worktrees outside the roots.
Missing, invalid or empty policy grants no new trust. Relative and missing roots
are ignored. Use only roots whose present and future checkouts should be trusted.

For an allowlisted checkout, preparation for the selected agent kind:

- Creates Claude's `projects[toplevel].hasTrustDialogAccepted = true`, using
  Claude's canonical forward-slash keys on Windows.
- Creates Codex's `projects[path].trust_level = "trusted"` at its repository lookup
  key, and records the current checkout's `.codex/hooks.json` approvals under
  `hooks.state["<checkout>/.codex/hooks.json:<event>:<group>:<handler>"].trusted_hash`.
  Explicit `untrusted` entries for the cwd, toplevel or common repository key
  prevent all Codex changes. Existing `enabled = false` hook settings survive.

Codex approvals use its normalized declaration fingerprint, verified against
Codex 0.172.0 `hooks/list` with an isolated home. Command and MCP tool declarations
are supported; prompt and agent handlers are unsupported by that Codex version.
The algorithm follows upstream
[discovery.rs](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/hooks/src/engine/discovery.rs)
and [fingerprint.rs](https://github.com/openai/codex/blob/rust-v0.172.0/codex-rs/config/src/fingerprint.rs).
It hashes the event, effective matcher and normalized individual handler, not
script contents. On each allowlisted launch, changed declarations receive current
approvals even if the repository is already trusted. This authorization applies
to the checkout's hook declarations; it does not approve user or plugin hooks.

Both agent configs are read again under their existing locks. New allowlisted
configs can be created; writes replace the file atomically, retaining unrelated
settings. Malformed agent configs are left intact and produce a `trust: not
written` line. Trust preparation failures leave the agent free to ask the user.

## Outside the roots

Existing propagation is unchanged: either kind's trust for the cwd, checkout,
common repository, main checkout or shared-clone origin may vouch for a checkout.
Claude trust stops at the git toplevel. Normal Codex worktrees use the common
repository key; bare layouts use the worktree key. Codex hook approvals are copied
from the main checkout or shared-clone origin only when creating a trust entry;
changed hashes still ask. Vega preserves existing Codex project choices. Repos
with no existing trust still ask, and no new hook approvals are computed there.

Tests use temporary policy files, fake `.claude.json` and `.codex/config.toml`,
and git repositories. They never operate on the host's live agent configs.
