Usage: vega skills lib add OWNER -s NAME...

Vendors skills from their owner repo into the library clone: runs `skills add
OWNER --copy -s NAME --agent universal -y` there (lands in .agents/skills,
recorded in its skills-lock.json), retrying with --full-depth when the skill is
not found at the top levels, then commits. OWNER: owner/repo on GitHub, a git
URL or a local path. Never pushes: push the printed commit with
`git -C <clone> push`. Refused on a dirty clone.

Libraries may provide an executable scripts/vega-skills-regenerate. It runs
from the clone root, without arguments, after vendoring and before staging all
changes (including generated files). For example, it can run scripts/readme-index.
A vendoring failure resets the initially clean clone. A generator or commit
failure leaves changes staged for recovery and reports the failure output;
fix the failure, regenerate if needed, stage and commit by hand.

Examples:
  vega skills lib add kunchenguid/axi -s axi
  vega skills lib add durandom/discord -s discord-search
