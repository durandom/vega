Health checks in parallel: five-second probe deadlines, six seconds
overall (including blocked files and subprocess cleanup):
vegad holds its lock; its recorded version equals ~/.local/bin/vega-post and
its binary is current; broker state is connected or a known local mode;
the configured mux answers a complete inventory read; inventory.rev has a heartbeat younger than 15 s;
a broker loopback reaches vegad's live inbox subscription.
On Rex this verifies the supported API revision, server incarnation and every
terminal detail read. A complete empty inventory is healthy; a missing UI is healthy.
A failed session scan, disconnect or deadline fails the mux check.
A known local broker state passes. It does not prove broker connectivity.

Exit 0 when all supported checks pass; exit 1 names every failed check.
--json emits one object with ok, checks [{name, ok, detail}], and omitted.
No services are started or restarted. No terminal receives input.
Delivery reports "not supported" for old vegads, local/quiesced mode or inbox-only
hosts, and "not ready" while a just started vegad sets up its workers (up to 180 s;
after that it fails). Those skips appear in omitted and do not fail the check.

The login_service information reports provisioning and loaded starter state.
It does not affect the health verdict; installation takes effect at next login.
The loopback uses a reserved scratch recipient and never stores mail, creates a
consumer or stream, sends a notification or types input. It proves broker ingress
and the live delivery subscription, not archive storage, consumer fetch/ack,
recipient lookup or terminal delivery. Its API deadline is four seconds.

Examples:
  vega post relay check
  vega post relay check --json
