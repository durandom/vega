Central SQL mode checks assigned identities with a five-second shared probe budget.
An unknown result means the check did not finish. JSON schema 2 exposes the endpoint,
registered clones, expected identities and health. Plain output adds recorded Git state.

With default replication, JSON uses schema 1 and skips the local doctor checks.
The projects, problems and doctor tables cover Beads. The git, git_problems
and worktrees_behind tables cover vegad's fetches and fast-forwards of each
repository's default branch.

An unknown doctor finding means the local check timed out or a file was
unavailable. Retry when the files are available locally. JSON skips doctor.

  vega bd status
  vega bd status --json --project github.com/team/repo
