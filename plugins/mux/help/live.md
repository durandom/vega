One host per call; defaults to this host. Includes shells and every live agent.
Uses the mux directly, without NATS, vegad or a cached UI snapshot.

JSON: {schema:1, at:<Unix milliseconds>, host:<registry host key>, terminals:[...]}
Each terminal has id, cwd, launch_cwd and optional agent, session, project.
Directories are absolute with symlinks resolved on the owning host.
An unreadable directory is null on that row. Session is omitted when unknown.

Exit 0 means the list is complete, including a successful empty list.
Unreachable mux, timeout or malformed output: non-zero exit and empty stdout;
diagnostics go to stderr. Retain worktrees on failure. If cwd is null, use
launch_cwd conservatively; both null means location unknown, so retain worktrees.
This is the cleanup contract; `ls --json` is the separate UI contract.
Remote realpath resolution requires python3 on the selected machine.

Examples:
  vega mux live --json
  vega mux live --json --machine io
  vega mux live

On Rex, native and detached terminals are included. Finished terminals and known
non-terminal blocks are excluded. Missing classification, a failed session scan,
foreign-host rows or changing enumeration reject the whole scan. `--machine` naming
this owner is local; another host is refused. Run this command on that owner until
remote vegad terminal routing is available. Remote refusal cannot authorize cleanup.
