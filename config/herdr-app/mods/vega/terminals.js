// Terminal facts come only from vega. Herdr supplies placement/order and its
// customizable programs.json descriptors (icons, display names and flags).
import { exec, shared, setShared, watchFolder, appHome, panes as appPanes, agents as appAgents, terminals as appPrograms, checking } from "herdr";
import * as fs from "fs/promises";
import { readModelEnabled } from "./read-model.js";

const INVENTORY = "vega.mux.inventory.v1";
const INVENTORY_KEY = "vega.mux.inventory.key";
// One mod per app watches vegad's snapshot and shares it: the first installed
// one in this order. setShared re-renders every mod, so the others only read.
const OWNERS = ["vega", "vega-window-tabs", "vega-sidebar", "vega-tabs", "vega-terminals", "vega-pane", "vega-services", "vega-inbox"];
let reading = null;
let lastAt = 0;
let stream = null;
let watching = false;
let lag = 0;
let owner = null;

function acceptInventory(data) {
  if (data?.schema !== 1 || !Array.isArray(data.terminals) || !Number.isFinite(data.at)) return false;
  const previous = inventory();
  if (Math.max(lastAt, previous?.at ?? 0) > data.at) return false;
  lastAt = data.at;
  if (data.stream) stream = data.stream;
  // vegad's rev changes only on a material change: no deep comparison here.
  if (previous && previous.stream === data.stream && previous.rev && previous.rev === data.rev) {
    // An inventory shared before the key existed gets its key without a rewrite.
    if (inventoryKey() === null) setShared(INVENTORY_KEY, `${previous.rev}:${previous.at}`);
    return false;
  }
  turn = null; // this run must not keep rows of the replaced inventory
  setShared(INVENTORY, data);
  // Readers detect a replacement through this tiny key, not the ~180 KB value.
  setShared(INVENTORY_KEY, `${data.rev ?? ""}:${data.at}`);
  return true;
}

// The inventory as last shared. With INVENTORY_KEY set, the large value crosses
// the host boundary once per replacement instead of once per call.
let held = { key: undefined, inventory: null };
function inventoryKey() { return shared(INVENTORY_KEY) ?? null; }
function inventory() {
  const key = inventoryKey();
  if (key === null) return shared(INVENTORY) ?? null; // set by an older reader
  if (held.key !== key) held = { key, inventory: shared(INVENTORY) ?? null };
  return held.inventory;
}
// The shared snapshot's rev, read from the key where there is one.
function sharedRev() {
  const key = inventoryKey();
  return key === null ? shared(INVENTORY)?.rev : key.slice(0, key.lastIndexOf(":"));
}

const revFile = path => path.replace(/[^\\/]+$/, "inventory.rev");

async function readBeat() {
  try { return JSON.parse(await fs.readFile(revFile(stream), "utf8")); } catch (_) { return null; }
}

// Reads the full snapshot only when its revision differs from the shared one.
async function readStream() {
  const beat = await readBeat();
  if (beat && beat.rev === sharedRev()) return false;
  try { return acceptInventory(JSON.parse(await fs.readFile(stream, "utf8"))); } catch (_) { return false; }
}

async function electedOwner() {
  for (const name of OWNERS) {
    try { await fs.readFile(`${appHome()}/mods/${name}/mod.json`, "utf8"); return name; } catch (_) {}
  }
  return null;
}

export function inventoryReady() { return Boolean(inventory()); }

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

export function startTerminals(cx, mod) {
  if (checking()) return;
  owner ??= electedOwner();
  const watch = () => {
    if (watching) return;
    watching = true;
    cx.spawn(async cx => {
      try {
        if (await owner !== mod) return;
        if (!stream && !readModelEnabled()) await refreshTerminals();
        cx.notify();
        if (!stream) return;
        const folder = stream.replace(/[\\/][^\\/]+$/, "");
        for (;;) {
          // Watch before reading: a replacement either appears in this read or
          // wakes the next one. Atomic files never expose partial snapshots.
          const changed = watchFolder(folder);
          if (await readStream()) cx.notify();
          await changed;
        }
      } catch (_) { /* Missing worker/directory: the recovery timer retries. */ }
      finally { watching = false; }
    });
  };
  if (!inventoryReady()) cx.spawn(async cx => { try { await refreshTerminals(); cx.notify(); } catch (_) {} });
  watch();
  cx.timer.every(5000, cx => {
    watch();
    cx.spawn(async cx => {
      const beat = stream ? await readBeat() : null;
      // vegad beats every 5 s. Recover a stalled worker through the CLI and
      // retain the last good snapshot during an outage.
      if (!beat || Date.now() - beat.at > 15000) {
        if (readModelEnabled()) { await readStream(); return; }
        try { await refreshTerminals(); cx.notify(); } catch (_) {}
        return;
      }
      if (beat.rev === sharedRev()) { lag = 0; return; }
      // The owner's watcher normally wins; take over only when it stays behind.
      if (++lag >= 2) { lag = 0; if (await readStream()) cx.notify(); }
    });
  });
}

const addressOf = id => id ? (id.machine ? `${id.machine}/` : "") + id.id : null;
const basename = s => (s ?? "").split(/[\\/]/).at(-1);
const seenStatus = t => t.agent?.status === "done" && Number(t.meta?.["herdr.seen"]) >= t.agent.turn ? "idle" : t.agent?.status ?? null;

// The rows below are rebuilt only when the inventory or a pane's Program
// descriptor changes: renders call these several times per frame, and mapping
// ~100 terminals each time overran the host's render budget (vega-105f.8).
// Callers must not mutate the returned rows.
let rows = { key: null, list: [], byAddress: new Map(), live: new Map() };
let catalog = { key: undefined, map: new Map() };

// Host data cannot change during one synchronous run (a render, a handler), so
// repeated calls in it share one result and make no further host calls. The
// microtask ends the run; the age is a backstop should the host drain late.
let turn = null;
function thisTurn() {
  const now = Date.now();
  if (!turn || now - turn.at > 50) {
    const mine = turn = { at: now };
    Promise.resolve().then(() => { if (turn === mine) turn = null; });
  }
  return turn;
}

function current() {
  const run = thisTurn();
  return run.rows ??= currentRows();
}

function currentRows() {
  const key = inventoryKey();
  const paneRows = appPanes().filter(p => p.terminal);
  const signature = key === null ? null : `${key}|${JSON.stringify(paneRows.map(p => [p.terminal, p.program ?? null]))}`;
  if (signature !== null && rows.key === signature) return rows;
  const programs = new Map(paneRows.map(p => [p.terminal, p.program]));
  // Only Program descriptors cross this app API, never its terminal facts.
  // New program kinds arrive with a new inventory, so the catalog follows it.
  if (key === null || catalog.key !== key)
    catalog = { key, map: new Map(appPrograms().map(({program}) => [program?.key, program])) };
  const list = (inventory()?.terminals ?? []).map(t => {
    const address = addressOf(t.id), kind = t.agent?.kind;
    const name = kind || basename(t.foreground?.name || t.foreground?.argv?.[0] || t.argv?.[0]);
    const program = programs.get(address) ?? catalog.map.get(name) ?? {key: name, name: t.template || name || "shell", agent: Boolean(t.agent), shell: /^(?:ba|z|fi)?sh$/.test(name)};
    return {...t, address, machine: t.id.machine, parent: addressOf(t.parent),
      state: t.state === "Live" ? "live" : "finished", agent: kind,
      status: seenStatus(t), turn: t.agent?.turn, program,
      foreground: t.foreground ? {...t.foreground, cwd: t.cwd} : null};
  });
  rows = { key: signature, list, byAddress: new Map(list.map(t => [t.address, t])),
    live: new Map(list.filter(t => t.state === "live").map(t => [t.address, t])) };
  return rows;
}

export function terminals() { return current().list; }

// Changes exactly when terminals() would return different rows; null when the
// inventory carries no key (an older reader shared it), so callers compare rows.
export function terminalsSignature() { return current().key; }

export function panes() {
  const run = thisTurn();
  return run.panes ??= paneRows();
}

function paneRows() {
  const byAddress = current().byAddress;
  return appPanes().map(p => {
    if (!p.terminal) return p; // A mod pane is entirely app UI.
    const t = byAddress.get(p.terminal);
    return {...p, title: t?.title ?? "", cwd: t?.cwd ?? null,
      status: t?.status ?? null, app: t?.agent ?? null};
  });
}

export function agents() {
  const run = thisTurn();
  return run.agents ??= agentRows();
}

function agentRows() {
  const byAddress = current().live;
  return appAgents().flatMap(a => {
    const t = byAddress.get(a.address);
    if (!t) return [];
    return [{...t, pane: a.pane, space: a.space, space_name: a.space_name,
      tab: a.tab, tab_index: a.tab_index, tab_name: a.tab_name, pane_name: a.pane_name,
      focused: a.focused, program: a.program, since: t.status_ms,
      pinned: Boolean(t.meta?.["herdr.pinned"]), seq: t.turn}];
  });
}
