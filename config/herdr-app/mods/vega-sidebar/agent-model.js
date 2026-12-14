import { agents, terminals, terminalsSignature } from "./terminals.js";

// One inventory for the sidebar and switcher, before view/activity filtering.
// terminals() is vegad's shared inventory in both read-model modes. Keep this
// compatibility adapter here so vega-105f.28 can replace it with daemon UI rows.
// Native herdr agents supply placement only, never terminal facts or membership.
let cached;
export function agentInventory() {
  const all = terminals(), native = agents();
  if (terminalsSignature() !== null && cached?.all === all && cached.native === native) return cached.rows;
  const placement = new Map(native.map(a => [a.address, a]));
  const rows = all.filter(a => a.state === "live"
    && !Object.hasOwn(a.meta ?? {}, "vega.window") && !a.meta?.["vega.worktree-owner"]
    && (a.program?.agent || a.agent || a.meta?.["vega.harness"] || a.report?.app
      || ["uac", "uber", "sentinel"].includes(a.meta?.["vega.role"])))
    .map(a => {
      const p = placement.get(a.address), id = a.meta?.["herdr.space"];
      const host = a.address.includes("/") ? a.address.split("/")[0] : null;
      return { ...a, pane: p?.pane, space: p?.space ?? (id ? (host ? `${host}/${id}` : id) : null),
        space_name: p?.space_name, tab: p?.tab, tab_index: p?.tab_index, tab_name: p?.tab_name,
        pane_name: p?.pane_name, focused: p?.focused, since: a.status_ms,
        pinned: Boolean(a.meta?.["herdr.pinned"]), seq: a.turn ?? 0 };
    });
  cached = { all, native, rows };
  return rows;
}
