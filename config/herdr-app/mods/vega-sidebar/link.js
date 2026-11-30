import { exec, notify, openOverlay, shared } from "herdr";

async function readJson(program, args, options) {
  try {
    const r = await exec(program, args, options);
    return r.code === 0 ? JSON.parse(r.stdout.slice(r.stdout.indexOf("{"))) : null;
  } catch (_) {
    return null;
  }
}

async function hasPrefix(location, prefix) {
  const info = await readJson("bd", ["info", "--readonly", "--json"], location);
  const config = info?.config;
  return config?.issue_prefix === prefix
    || (config?.allowed_prefixes ?? "").split(",").some(item => item.trim() === prefix);
}

async function resolve(prefix, source) {
  const origin = { cwd: source?.cwd, on: source?.machine || null, timeout: 5000 };
  if (origin.cwd && await hasPrefix(origin, prefix)) return origin;

  const local = await readJson("vega", ["bd", "status", "--json"], { timeout: 5000 });
  const now = Date.now() / 1000;
  const badges = (shared("vega.badges") ?? []).filter(row => now - row.at <= 60);
  const candidates = new Map();
  for (const row of [...(local?.projects ?? []), ...badges]) {
    const location = { cwd: row.checkout, on: row.machine || null, timeout: 5000 };
    if (!location.cwd || (location.cwd === origin.cwd && location.on === origin.on)) continue;
    const key = JSON.stringify([location.on, location.cwd]);
    candidates.set(key, { project: row.project, location });
  }
  const matches = (await Promise.all([...candidates.values()].map(async candidate =>
    await hasPrefix(candidate.location, prefix) ? candidate : null))).filter(Boolean);
  if (new Set(matches.map(candidate => candidate.project)).size > 1) {
    throw new Error(`More than one project uses the Beads prefix "${prefix}". Open the link from its project checkout.`);
  }
  const preferred = matches.find(candidate => candidate.location.on === origin.on) ?? matches[0];
  if (!preferred) throw new Error(`No reachable project uses the Beads prefix "${prefix}".`);
  return preferred.location;
}

export async function handleLink({link, source}) {
  if (link?.kind !== "url" || !link.url.startsWith("vega-bead:")) return "pass";
  const match = /^vega-bead:(?:\/\/)?(([A-Za-z0-9_]+(?:-[A-Za-z0-9_]+)*)-[A-Za-z0-9]+(?:\.[0-9]+)*)$/.exec(link.url);
  if (!match || match[0] !== link.url) {
    notify({ title: "Invalid Beads link", level: "warning" });
    return "handled";
  }
  const [, id, prefix] = match;
  try {
    const location = await resolve(prefix, source);
    const r = await exec("bd", ["show", "--readonly", "--no-color", "--long", "--", id], { ...location, timeout: 15000 });
    if (r.code !== 0) throw new Error((r.stderr || r.stdout || `bd show exited ${r.code}`).trim().split("\n")[0]);
    openOverlay({ mod: "vega-sidebar", kind: "dialog", width: 0.8, height: 0.8,
      props: { bead: id, beadText: r.stdout } });
  } catch (e) {
    notify({ title: `Could not open ${id}`, body: String(e.message ?? e), level: "warning" });
  }
  return "handled";
}
