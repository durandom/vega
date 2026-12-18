Usage: vega uac audit [--repo PATH]

Read-only inventory before moving a checkout and its linked worktrees.
--repo PATH selects any checkout (default: current directory).

TOON tables include branches with no upstream or ahead/unknown upstream,
stash refs, worktree state, uncommitted paths, untracked paths, ignored paths,
and recorded Beads ahead counts from the same store as vega bd status.
Only names and metadata are printed: no file contents, stash messages,
commit messages, remote URLs or Beads error text.

Uses local refs without fetching. Patch counts use git cherry (patch IDs)
against origin/main, falling back to main; unknown if neither exists.
Merge commits are excluded by git cherry. Unique patches may already be
present through squash merges. Counts are evidence for review, not deletion.
Missing/unreadable upstreams and worktrees are explicitly unknown/unavailable.
Ignored files include build output as well as local configuration.
Beads counts are cached, with last sync time; unregistered is not zero.
No files are copied, no credential values read, no bd command invoked.
