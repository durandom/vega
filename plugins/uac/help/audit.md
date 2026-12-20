Usage: vega uac audit [--repo PATH]

Read-only inventory before moving a checkout and its linked worktrees.
--repo PATH selects any checkout (default: current directory).

TOON tables include branches with no upstream or ahead/unknown upstream,
stash refs, worktree state, uncommitted paths, untracked paths, ignored paths,
and local Beads registration data. After central cutover use vega bd status
for SQL health. Audit shows the registration type without contacting SQL.
Only names and metadata are printed: no file contents, stash messages,
commit messages, remote URLs or Beads error text.

Uses local refs without fetching. Shows FETCH_HEAD age in seconds; warns
when older than 1 hour or unavailable. Refresh refs before trusting pushed status.
Patch counts use git cherry (patch IDs) against origin/main, falling back
to main; unknown if neither exists.
merged_into_main is ancestry against the same main ref (yes/no/unknown),
including branches without upstreams. Merge commits are excluded by git cherry.
Unique patches may already be present through squash merges. Counts are evidence for review, not deletion.
Missing/unreadable upstreams and worktrees are explicitly unknown/unavailable.
Ignored files include build output as well as local configuration; .beads/
internals collapse to one row per worktree and must not be copied.
In replication mode Beads ahead counts and last sync times are cached.
Existing .beads without provisioning warns to run vega bd init --adopt on
the old host first; plain init on the new host would strand its history.
No files are copied, no credential values read, no bd command invoked.
Not covered: host-bound state outside the repo (XDG config/data dirs,
host-local inventories, browser state); it stays on the old host, so
inventory it and arrange access or migration separately.
