// Terminal facts come only from vega. Herdr supplies placement/order and its
// customizable programs.json descriptors (icons, display names and flags).
import { exec, shared, setShared, watchFolder, panes as appPanes, agents as appAgents, terminals as appPrograms, checking } from "herdr";
import * as fs from "fs/promises";

const INVENTORY = "vega.mux.inventory.v1";
let reading = null;
let lastAt = 0;

function acceptInventory(data) {
  if (data?.schema !== 1 || !Array.isArray(data.terminals) || !Number.isFinite(data.at)) return false;
  const previous = shared(INVENTORY);
  if (Math.max(lastAt, previous?.at ?? 0) > data.at) return false;
  lastAt = data.at;
  if (previous?.stream === data.stream && JSON.stringify(previous?.terminals) === JSON.stringify(data.terminals)) return false;
  setShared(INVENTORY, data);
  return true;
}

export function inventoryReady() { return Boolean(shared(INVENTORY)); }

export async function refreshTerminals() {
  if (reading) return reading;
  reading = (async () => {
    const r = await exec("vega", ["mux", "ls", "--json"], {timeout: 10000});
    if (r.code !== 0) throw new Error("Terminal inventory unavailable");
    const data = JSON.parse(r.stdout);
    acceptInventory(data);
    return data;
  })();
  try { return await reading; } finally { reading = null; }
}

export function startTerminals(cx) {
  if (checking()) return;
  let watching = false;
  const start = () => {
    if (watching) return;
    watching = true;
    cx.spawn(async cx => {
      try {
        const data = await refreshTerminals();
        cx.notify();
        if (!data?.stream) return;
        const folder = data.stream.replace(/[\\/][^\\/]+$/, "");
        for (;;) {
          // Watch before reading: a replacement either appears in this read or
          // wakes the next one. Atomic files never expose partial snapshots.
          const changed = watchFolder(folder);
          try { if (acceptInventory(JSON.parse(await fs.readFile(data.stream, "utf8")))) cx.notify(); } catch (_) {}
          await changed;
        }
      } catch (_) { /* Missing worker/directory: the recovery timer retries. */ }
      finally { watching = false; }
    });
  };
  start();
  cx.timer.every(5000, cx => {
    start();
    // Heartbeats refresh at even without changes. Recover a stalled worker
    // using the CLI; retain the last good snapshot during an outage.
    if (Date.now() - Math.max(lastAt, shared(INVENTORY)?.at ?? 0) > 15000)
      cx.spawn(async cx => { try { await refreshTerminals(); cx.notify(); } catch (_) {} });
  });
}

const addressOf = id => id ? (id.machine ? `${id.machine}/` : "") + id.id : null;
const basename = s => (s ?? "").split(/[\\/]/).at(-1);
const seenStatus = t => t.agent?.status === "done" && Number(t.meta?.["herdr.seen"]) >= t.agent.turn ? "idle" : t.agent?.status ?? null;

export function terminals() {
  const programs = new Map(appPanes().filter(p => p.terminal).map(p => [p.terminal, p.program]));
  // Only Program descriptors cross this app API, never its terminal facts.
  const catalog = new Map(appPrograms().map(({program}) => [program?.key, program]));
  return (shared(INVENTORY)?.terminals ?? []).map(t => {
    const address = addressOf(t.id), kind = t.agent?.kind;
    const key = kind || basename(t.foreground?.name || t.foreground?.argv?.[0] || t.argv?.[0]);
    const program = programs.get(address) ?? catalog.get(key) ?? {key, name: t.template || key || "shell", agent: Boolean(t.agent), shell: /^(?:ba|z|fi)?sh$/.test(key)};
    return {...t, address, machine: t.id.machine, parent: addressOf(t.parent),
      state: t.state === "Live" ? "live" : "finished", agent: kind,
      status: seenStatus(t), turn: t.agent?.turn, program,
      foreground: t.foreground ? {...t.foreground, cwd: t.cwd} : null};
  });
}

export function panes() {
  const byAddress = new Map(terminals().map(t => [t.address, t]));
  return appPanes().map(p => {
    if (!p.terminal) return p; // A mod pane is entirely app UI.
    const t = byAddress.get(p.terminal);
    return {...p, title: t?.title ?? "", cwd: t?.cwd ?? null,
      status: t?.status ?? null, app: t?.agent ?? null};
  });
}

export function agents() {
  const byAddress = new Map(terminals().filter(t => t.state === "live").map(t => [t.address, t]));
  return appAgents().flatMap(a => {
    const t = byAddress.get(a.address);
    if (!t) return [];
    return [{...t, pane: a.pane, space: a.space, space_name: a.space_name,
      tab: a.tab, tab_index: a.tab_index, tab_name: a.tab_name, pane_name: a.pane_name,
      focused: a.focused, program: a.program, since: t.status_ms,
      pinned: Boolean(t.meta?.["herdr.pinned"]), seq: t.turn}];
  });
}
