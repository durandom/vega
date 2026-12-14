// QuickJS has no Unix sockets or streaming child output. One lease renewal per
// live reader per minute enables vegad's cached projection. Data timers use files.
import { shared, setShared, watchFolder, checking, exec, notify } from "herdr";
import * as fs from "fs/promises";

let enabled;
export function readModelEnabled() { return enabled ??= shared("vega.read-model") === true; }
let current = null, reading = null, lastRead = 0;
const KEY = "vega.read-model.rev";
let heldKey, path = null, nextClient = 0;
const session = `${Date.now()}-${Math.random()}`;
let toastReader = false, toastReading = null;
const TOAST_SEEN = "vega.toasts.seen.v1";

// Reserve and flush before notifying. A crash can lose a toast between these
// steps, but cannot replay one after an app restart. Only shown IDs are acked.
export async function refreshToasts() {
  if (!readModelEnabled() || checking() || !toastReader || !path) return;
  if (toastReading) return toastReading;
  toastReading = (async () => {
    try {
      const data = JSON.parse(await fs.readFile(path.replace(/state\.json$/, "toasts.json"), "utf8"));
      if (data.schema !== 1 || !Array.isArray(data.toasts) || data.toasts.length > 32) return;
      const ids = [];
      for (const row of data.toasts) {
        if (typeof row.id !== "string" || row.id.length > 128 || !row.id ||
            typeof row.title !== "string" || row.title.length > 256 ||
            typeof row.text !== "string" || row.text.length > 4096 ||
            !["info", "success", "warning", "error"].includes(row.class) ||
            !Number.isFinite(row.expires_at_ms) || row.expires_at_ms <= Date.now()) continue;
        const seen = JSON.parse(localStorage.getItem(TOAST_SEEN) ?? "{}");
        for (const [id, entry] of Object.entries(seen)) if (entry.expires <= Date.now()) delete seen[id];
        if (!Object.hasOwn(seen, row.id)) {
          if (Object.keys(seen).length >= 256) continue;
          seen[row.id] = {expires: row.expires_at_ms, shown: false};
          localStorage.setItem(TOAST_SEEN, JSON.stringify(seen));
          await localStorage.flush();
          if (row.expires_at_ms <= Date.now()) continue;
          notify({title: row.title, body: row.text, level: row.class});
          // Re-read after the await: other views can have reserved other IDs.
          const latest = JSON.parse(localStorage.getItem(TOAST_SEEN) ?? "{}");
          latest[row.id] = {expires: row.expires_at_ms, shown: true};
          localStorage.setItem(TOAST_SEEN, JSON.stringify(latest));
          await localStorage.flush();
          ids.push(row.id);
        } else if (seen[row.id].shown) ids.push(row.id);
      }
      if (ids.length) await exec("vega", ["api", "call", "ui.toast.ack", JSON.stringify({ids})], {timeout: 2000});
    } catch (_) { /* A failed ack is retried from the next file read, without showing again. */ }
  })();
  try { await toastReading; } finally { toastReading = null; }
}
export function readModel() {
  const key = shared(KEY);
  if (key !== heldKey) { heldKey = key; current = shared("vega.read-model.data") ?? null; }
  return current;
}
function streamPath() {
  return shared("vega.mux.inventory.v1")?.stream?.replace(/[\\/]mux[\\/]inventory\.json$/, "/ui/state.json") ?? null;
}
function available(data) {
  return data?.schema === 1 && Date.now() - data.at_ms <= 15000 &&
    (data.valid_until_ms == null || Date.now() < data.valid_until_ms);
}
export function projectOverview(project) { const data = readModel(); return available(data) ? data.projects?.[project] ?? null : null; }
function metadata(data, beat) {
  const meta = beat.metadata ?? {};
  data.at_ms = beat.at_ms; data.valid_until_ms = beat.valid_until_ms;
  if (meta.sources) data.sources = meta.sources;
  if (meta.health) data.health = meta.health;
  for (const [project,view] of Object.entries(data.projects ?? {})) {
    if (meta.sources) view.sources = meta.sources;
    for (const row of view.capacity?.windows ?? []) {
      const times=meta.capacity_times?.[JSON.stringify([row.provider,row.account_id,row.window,row.scope])];
      if (times) {
        for (const name of ["sample_age","resets_in","runs_out_in"]) row[name]=times[name];
        if (row.credits) row.credits.observed_at=times.credits_observed_at;
      }
    }
    for (const row of view.ci ?? []) {
      const polled=meta.ci_polled?.[JSON.stringify([project,row.target])];
      if (polled != null) row.polled=polled;
    }
  }
  for (const row of data.attention?.rows ?? []) {
    const at = meta.attention_at?.[`${row.machine ?? ""}/${row.project}`];
    if (at != null) row.at = at;
  }
  if (data.machines?.keychains) {
    if (meta.keychain_at != null) data.machines.keychains.at = meta.keychain_at;
    for (const row of data.machines.keychains.rows ?? []) {
      if (meta.keychains_at?.[row.host] != null) row.at = meta.keychains_at[row.host];
    }
  }
  return data;
}
export async function refreshReadModel(cx) {
  if (!readModelEnabled() || checking()) return;
  if (reading) return reading;
  reading = (async () => {
    path ??= streamPath();
    let data = null;
    try {
      if (path) {
        const beat = JSON.parse(await fs.readFile(path.replace(/state\.json$/, "state.rev"), "utf8"));
        if (beat.schema === 1 && beat.active === true && available(beat)) {
          data = current?.rev === beat.rev && current?.stream === path ? current : JSON.parse(await fs.readFile(path, "utf8"));
          data = data?.rev === beat.rev ? metadata(data, beat) : null;
        }
      }
    } catch (_) {}
    if (!available(data)) data = null;
    const key = data ? `${data.stream}:${data.rev}` : "unavailable";
    lastRead = Date.now();
    const changed = heldKey !== key;
    current = data; heldKey = key;
    if (shared(KEY) !== key) { setShared("vega.read-model.data", data); setShared(KEY, key); }
    if (changed) cx.notify();
  })();
  try { await reading; } finally { reading = null; }
}
export function startReadModel(cx, listener = null, projects = () => [], toasts = false) {
  if (!readModelEnabled() || checking()) return;
  toastReader ||= toasts;
  const client = `herdr-app:${session}:${++nextClient}`;
  let renewing = false, watching = false;
  const renew = async () => {
    if (renewing) return;
    renewing = true;
    try {
      const params = {client, ttl_s: 120, projects: [...new Set(projects().filter(Boolean))], toast: toasts};
      const result = await exec("vega", ["api", "call", "ui.want", JSON.stringify(params)], {timeout: 10000});
      if (result.code === 0) path = JSON.parse(result.stdout).stream ?? path;
    } catch (_) { /* No process retry until the next one-minute renewal. */ }
    finally { renewing = false; }
  };
  const refresh = async cx => { await refreshToasts(); await refreshReadModel(cx); listener?.(cx); };
  const watch = () => {
    if (watching || !path) return;
    watching = true;
    cx.spawn(async cx => {
      try {
        for (;;) {
          const changed = watchFolder(path.replace(/[\\/][^\\/]+$/, ""));
          const delay = 2000 - (Date.now() - lastRead);
          if (delay > 0) await cx.sleep(delay);
          await refresh(cx); await changed;
        }
      } catch (_) {} finally { watching = false; }
    });
  };
  cx.spawn(async cx => { await renew(); await refresh(cx); watch(); });
  cx.timer.every(60000, cx => { cx.spawn(async () => { await renew(); }); });
  cx.timer.every(5000, cx => { cx.spawn(async cx => { await refresh(cx); watch(); }); });
  // Recover a missed folder wake within the 4 s delivery deadline. Only the
  // vega status mod consumes toasts; project windows only lease their data.
  if (toasts) cx.timer.every(1000, cx => { cx.spawn(async () => { await refreshToasts(); }); });
}
