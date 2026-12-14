// The QuickJS host has TCP but no Unix sockets or streaming child output.
// This adapter reads vegad's API projection outside render. No process on timers.
import { shared, setShared, watchFolder, checking } from "herdr";
import * as fs from "fs/promises";

// One persistent mod setting in herdr shared state, sampled once at app start.
let enabled;
export function readModelEnabled() { return enabled ??= shared("vega.read-model") === true; }
let current = null, reading = null, lastRead = 0;
const KEY = "vega.read-model.rev";
let heldKey;
let path = null;

// Consumers keep the parsed object in module memory. Cross-mod reads use one
// small key, and only fetch the value when that key changes.
export function readModel() {
  const key = shared(KEY);
  if (key !== heldKey) { heldKey = key; current = shared("vega.read-model.data") ?? null; }
  return current;
}
function streamPath() {
  const inventory = shared("vega.mux.inventory.v1");
  return inventory?.stream?.replace(/[\\/]mux[\\/]inventory\.json$/, "/ui/state.json") ?? null;
}
function available(data) { return data?.schema === 1 && Date.now() - data.at_ms <= 15000; }
export function projectOverview(project) { const data = readModel(); return available(data) ? data.projects?.[project] ?? null : null; }

export async function refreshReadModel(cx) {
  if (!readModelEnabled() || checking()) return;
  if (reading) return reading;
  reading = (async () => {
    path ??= streamPath();
    let data = null;
    try { if (path) data = JSON.parse(await fs.readFile(path, "utf8")); } catch (_) {}
    if (!available(data)) data = null;
    const key = data ? `${data.stream}:${data.rev}` : "unavailable";
    lastRead = Date.now();
    // Heartbeats refresh freshness in this owner's memory without setShared.
    const changed = heldKey !== key;
    current = data; heldKey = key;
    if (shared(KEY) !== key) {
      setShared("vega.read-model.data", data);
      setShared(KEY, key);
    }
    if (changed) {
      cx.notify();
    }
  })();
  try { await reading; } finally { reading = null; }
}
export function startReadModel(cx, listener = null) {
  if (!readModelEnabled() || checking()) return;
  // Each view owns its recovery timer. Closing the first project window must
  // not strand a module-wide owner when another window opens. Concurrent reads
  // share the in-flight promise; watchFolder shares the underlying folder watch.
  let watching = false;
  const refresh = async cx => { await refreshReadModel(cx); listener?.(cx); };
  const watch = () => {
    if (watching || !path) return;
    watching = true;
    cx.spawn(async cx => {
      try {
        for (;;) {
          const changed = watchFolder(path.replace(/[\\/][^\\/]+$/, ""));
          // Coalesce folder wakes; parse only in this async task.
          const delay = 2000 - (Date.now() - lastRead);
          if (delay > 0) await cx.sleep(delay);
          await refresh(cx);
          await changed;
        }
      } catch (_) { /* Recovery timer retries absent/reclaimed watchers. */ }
      finally { watching = false; }
    });
  };
  cx.spawn(async cx => { await refresh(cx); watch(); });
  cx.timer.every(5000, cx => { cx.spawn(async cx => { await refresh(cx); watch(); }); });
}
