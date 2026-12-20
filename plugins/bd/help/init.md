By default, provision a stealth, server-mode clone for vegad replication.
The database defaults to the uppercase repo name with punctuation replaced by
underscores. The prefix defaults to the repo name. Set VEGA_BD_REMOTE or
~/.config/vega/bd.remote. Creating a missing database also requires VEGA_BD_SQL
or ~/.config/vega/bd.sql and the titan-dolt secret. Repeating init on the same
remote refreshes the registration. --adopt moves existing history to the remote
and backs up .beads under $XDG_STATE_HOME/vega/bd/backup.

In central mode, attach the already provisioned database assigned to this checkout.
Each init verifies the database, project ID and prefix with a read-only query.
Omit --database and --prefix or match the assignment. Preserve existing local
history for UAC migration. Central mode rejects --adopt.

  vega bd init
  vega bd init --database SPELLKAVE --prefix sk
  vega bd init --adopt   # replication only
