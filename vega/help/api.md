Call the local vegad API. This command never starts vegad.

Usage:
  vega api call <method> [json]
  vega api watch inventory.watch

Replies and watch events are JSON lines. Watch prints the subscription reply
(including the snapshot), then events. After a disconnect it reconnects with
backoff and prints a fresh subscription snapshot. Ctrl-C stops the watch.
The first request on every connection is hello (schema negotiation).

Examples:
  vega api call hello
  vega api call health
  vega api call inventory.get '{}'
  vega api watch inventory.watch
