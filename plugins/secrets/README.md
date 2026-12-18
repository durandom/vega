# vega secrets

Supplies API keys to tools, projects and agents without ever printing them. The originals stay in 1Password; each
host gets age ciphertext and decrypts only the secrets meant for it. A command or a direnv project gets just one
tool's secrets in its env, and `scan` finds keys lying in `.envrc` and `.env` files.

Commands: `vega secrets`, `run --for <tool>`, `scan`, `host`,
`git-credential` (`get`/`store`/`erase`/`serve`) (`set`, `adopt` and `rekey` are the Slayer's).

Design: [secrets.md](../../docs/design/secrets.md). Sentinel Git credentials:
[sentinel-git-credentials.md](../../docs/design/sentinel-git-credentials.md).

Agent guide: `vega skills secrets`

## Operator wiring (no secret values below)

Ganymede is the default admin, proteus the fallback on SSH transport failure
(exit 255: connection or SSH authentication failure). Both must have identical policy. Each sentinel has a dedicated SSH
transport key, distinct from an account's GitHub SSH key. On **each admin**, bind
that public key to a fixed caller in `authorized_keys` (replace the binary path
with the installed absolute path; never accept the caller from client input):

```text
restrict,command="/absolute/path/vega secrets git-credential serve --caller triton" ssh-ed25519 <triton-public-transport-key>
restrict,command="/absolute/path/vega secrets git-credential serve --caller rhea" ssh-ed25519 <rhea-public-transport-key>
```

The forced command accepts only `SSH_ORIGINAL_COMMAND` equal to
`vega secrets git-credential serve`, with one strict credential request on stdin.
Shell commands, caller overrides, extra frames and unknown fields are rejected.
The SSH transport key can request only that caller's allowlisted repositories;
`restrict` disables PTY, forwarding and user rc execution. Do not authorize the
same key elsewhere for unrestricted admin access. Configure the sentinel's SSH
aliases `ganymede` and `proteus` with that identity, `IdentitiesOnly yes` and a
pinned known_hosts entry. No agent forwarding is used.

Admin policy: `$XDG_CONFIG_HOME/vega/sentinel-git-credentials.json` (default
`~/.config/vega/...`), owned by the admin account, never writable by sentinels.
Example with **placeholder installation IDs**, not App IDs:

```json
{
  "callers": {
    "triton": ["durandom/vega"],
    "rhea": ["durandom/vega", "b4mad-technologies/orrery"]
  },
  "apps": {
    "durandom": {"installation": 111, "secret": "durandom-app"},
    "b4mad-technologies": {"installation": 222, "secret": "b4mad-app"}
  }
}
```

Only `durandom/*` selects App 6284061; only `b4mad-technologies/*` selects
App 6284085. Each repository still needs an exact lowercase allowlist entry for
the key's caller. The secret manifest must authorize tool `sentinel-git` and
hosts ganymede/proteus only. The Slayer provisions each PEM with `vega secrets
set <name> --for sentinel-git --hosts ganymede,proteus --op <1Password-reference>`
on the admin host; use the existing secrets provisioning workflow. Do not run
that command in an agent tool, grant rhea/triton PEM access or copy any PEM there.

The UAC configures sentinel Git with a credential-free HTTPS remote and the
helper below, resetting all previous helpers. Disable prompting and tracing in
the sentinel environment (`GIT_TERMINAL_PROMPT=0`, `GIT_TRACE=0`,
`GIT_TRACE_CURL=0`, `GIT_CURL_VERBOSE=0`); do not attach terminal/log capture to
the helper. For example, the Git invocation can use:

```sh
GIT_TERMINAL_PROMPT=0 git -c credential.helper= \
  -c 'credential.helper=!vega secrets git-credential' \
  -c credential.useHttpPath=true -c credential.interactive=false push
```

Git credential protocol stdout and stderr-only failure diagnostics are an
intentional [protocol exception](../../docs/design/agent-tooling-principles.md#git-credential-protocol-exception)
to AXI's normal TOON stdout. The shim is unchanged.
No fallback occurs on server-side repository authorization, policy or minting
failures (exit 1). Restore
admin connectivity/configuration before retrying; no account-key fallback.
