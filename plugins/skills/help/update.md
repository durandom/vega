Usage: vega skills lib update [NAME...]

Re-vendors skills from the owner recorded in the library clone's
skills-lock.json (all vendored skills without NAME), as `lib add` does, and
commits the changes. Fixes `library_stale`. Never pushes: push the printed
commit with `git -C <clone> push`. Refused on a dirty clone. Skills the library
owns itself (skills/NAME) are not vendored and cannot be updated here.

If present, executable scripts/vega-skills-regenerate runs from the clone root
without arguments after vendoring; all its output files are staged too.
A generator or commit failure reports its output and leaves changes staged
for recovery: fix the failure, regenerate if needed, stage and commit by hand.

Examples:
  vega skills lib update discord-search
  vega skills lib update
