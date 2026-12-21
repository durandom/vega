Review and acknowledge the owner's live steering requests.

Usage:
  vega uac dispatch [--json]
  vega uac dispatch ack SEQUENCE REVISION --action start --bead ID --tier balanced
  vega uac dispatch ack SEQUENCE REVISION --action refuse --reason "why"
  vega uac dispatch stop "reason"
  vega uac dispatch reset "review evidence"

Only the current registered UAC can acknowledge, stop or reset. A read or inbox
acknowledgment is not a dispatch acknowledgment. Reread the authoritative ticket.
Ack start reserves an ID; it never claims or spawns. Claim the bead as the UAC,
then pass --dispatch ID to the existing vega mux spawn --bead ID workflow.
Mux rechecks Hold, mode, limits and fresh Codex headroom immediately before launch.
Flagship requires the bead's explicit tier:flagship label.

Duplicate acks return their original receipt; stale/different acks fail. A lost
launch receipt retains its slot: inspect pane, mail and branch before retrying.
Never infer a replacement from a timeout. Keep the claim and dispatch ID in notes.
The UAC renews the claim with bd heartbeat ID while work is active or parked.

Default mode is off. Live activation is a manual UAC step after seven preview days.
Stop persists off and preserves claims and Holds. Reset records the UAC's review;
set mode off first. Reset clears the stop latch, never enables live or frees slots.
Unknown capacity blocks automatic launches; limits are two unsettled sentinels
and eight reserved starts per UTC day. Failed/uncertain launches keep their counts.
