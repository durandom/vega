# Sentinel Git credentials

Status: approved by parent, 2026-12-18 (mail 1746). Bead: vega-w60ws.4.2.4.

Sentinels use HTTPS Git with GitHub App installation tokens. Only an admin host
(ganymede by default, proteus on SSH transport failure) loads the App PEM
through the in-process `vega-secrets` lookup. The Slayer provisions that encrypted secret from its 1Password Private
item; neither provisioning nor real-secret access is part of development/tests.
The PEM is never delivered to rhea/triton. App IDs are 6284061 (durandom-sentinel)
and 6284085 (b4mad-tech-sentinel); installation IDs are separate configuration.

The [triton builder](triton-builder.md) has no outbound SSH or GitHub
grant. Ganymede supplies the bundle and fetches branches over inbound SSH.

## Request and delivery

Add an explicit `vega secrets git-credential` helper, configured only for sentinel
Git operations. Git sends its credential protocol request on stdin (`get`,
`store`, `erase` operation in argv). For `get`, the helper validates HTTPS,
`github.com`, and an exact `owner/repo` path, then forwards the request through
an authenticated admin-host forced command with piped stdin/stdout. Each
sentinel key is bound to a fixed caller; the admin allowlists repos per caller.
Reuse the existing host SSH transport with batch mode and host-key verification;
do not use agent mail, NATS messages, terminal execution/capture, or any transport that
persists command output. Secret output must flow directly between subprocess
pipes, never through an agent-visible command result.

The admin-side mint command reads the request from stdin, checks an explicit
allowlist mapping repository to App, installation and PEM secret name, signs a
short-lived RS256 App JWT in memory, and requests an installation token from
GitHub. The request names exactly one repository and `contents: write`; optional
additional permissions require an explicit design/configuration decision. Never
mint an installation-wide token when the repository is absent or unrecognized.
Return exactly `username=x-access-token`, `password=<token>` and
`password_expiry_utc=<Unix-seconds>` in Git's credential protocol over the same
private pipe. The client validates all three fields before returning them to Git. Tokens and PEMs never enter argv, URLs,
environment variables, files, logs, audit values, or the Git configuration.

Configure `credential.useHttpPath=true`, reset inherited credential helpers for
the sentinel invocation, and use only this helper. `store` and `erase` consume
input without persisting it. Disable interactive fallback. Existing SSH remotes
must be changed explicitly to credential-free HTTPS URLs; do not silently
rewrite ordinary Git calls or change the shim's stdout/exit-code contracts.

## Scope, lifetime and failures

The admin allowlist is authoritative, not repository-controlled configuration.
The existing authenticated host connection defines who may request its allowed
repositories; this is a host/user boundary, not isolation between processes of
the same user (see [secrets.md](secrets.md)). Credentials are not cached: each
`get` mints anew. GitHub expires installation tokens after one hour; reject
missing, expired or unexpectedly long expiry responses. Use the returned expiry
with a 30-second remaining-life safety margin and 120-second upper-bound clock
skew tolerance. This does not extend GitHub's actual one-hour token lifetime. GitHub branch protections still govern pushes; an
App token itself is scoped to a repository, not a feature branch.

Missing admin configuration/key, unknown repo, malformed/oversized protocol
input, unsupported host/protocol, SSH failure/timeout, signing failure, GitHub
denial/rate limit, malformed token or invalid expiry all fail closed with a
nonzero exit and a value-free diagnostic. No raw API bodies or subprocess
stderr containing credentials are echoed. No fallback to account SSH keys.
SSH exit 255 (connection or SSH authentication failure) tries proteus; admin
policy, repository authorization and minting failures exit 1 without fallback.
Timeouts bound transport/API work; retries require a fresh request. Clocks
should be synchronized: larger clock drift can fail JWT or expiry validation.

## Validation and rollout

Tests generate a disposable fake App RSA key in process memory at runtime,
using test-only `rsa`/`rand` dependencies, plus a local fake GitHub API and
a fake transport. Cover JWT verification, exact repository/permission scope,
Git protocol operations, expiry, failure redaction and absence of persisted
tokens. No PEM fixtures are stored in the repository or written by tests.
Tests must never load the user's secret store or contact GitHub.

The CLI adds `serde`/`serde_json` for strict policy and API JSON, `jsonwebtoken`
for RS256 signing from GitHub's PKCS#1/PKCS#8 PEMs, `ureq` for bounded HTTPS
(no redirects or ambient proxies), and `time` for GitHub's RFC3339 expiry.
Avoiding `time` would require a custom date parser; reuse the workspace's
existing version instead. Git's capability and WWW-Authenticate metadata is
ignored on the client and stripped before the strict admin request.

The UAC configures the admin allowlist, authenticated pipe transport and sentinel
HTTPS/helper settings. The Slayer installs each App on the selected repositories,
grants contents write, and provisions its PEM on ganymede/proteus only. An actual
triton feature-branch push is a separate operator verification requiring that
wiring; remove account SSH keys only after it succeeds.

Reference: [GitHub installation authentication](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/authenticating-as-a-github-app-installation).

Operator commands and policy example: [secrets README](../../plugins/secrets/README.md#operator-wiring-no-secret-values-below).
