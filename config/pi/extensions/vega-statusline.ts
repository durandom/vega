// Managed by vega config (pi.statusline); restart pi after applying.
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { watch, type FSWatcher } from "node:fs";
import { readFile } from "node:fs/promises";
import { dirname, join } from "node:path";

interface TerminalFacts {
  role?: string;
  project?: string;
  bead?: string;
  parent?: string;
  mail?: string;
  git?: string;
  effort?: string;
  uac?: string;
  notes?: string;
  decisions?: string;
  waiting?: string;
}

interface ThemeColors {
  pi: string;
  uacLabel: string;
  uac: string;
  notes: string;
  decisions: string;
  waiting: string;
  projectColors: Record<string, string>;
}

const DEFAULT_THEME: ThemeColors = {
  pi: "#1f8fb0",
  uacLabel: "u\u25b2c",
  uac: "#e5484d",
  notes: "#e0a020",
  decisions: "#9d6bf0",
  waiting: "#f07830",
  projectColors: {},
};

function colorEnabled(): boolean {
  const noColor = process.env.NO_COLOR;
  return !noColor || noColor.length === 0;
}

function parseHex(hex: string): [number, number, number] | null {
  if (!/^#[0-9a-fA-F]{6}$/.test(hex)) return null;
  return [
    Number.parseInt(hex.slice(1, 3), 16),
    Number.parseInt(hex.slice(3, 5), 16),
    Number.parseInt(hex.slice(5, 7), 16),
  ];
}

function fg(text: string, hex: string, bold = false): string {
  if (!text || !colorEnabled()) return text;
  const rgb = parseHex(hex);
  if (!rgb) return text;
  const prefix = bold ? `1;38;2;${rgb[0]};${rgb[1]};${rgb[2]}` : `38;2;${rgb[0]};${rgb[1]};${rgb[2]}`;
  return `\x1b[${prefix}m${text}\x1b[0m`;
}

function dim(text: string): string {
  if (!text || !colorEnabled()) return text;
  return `\x1b[2m${text}\x1b[0m`;
}

function codePointWidth(cp: number, nextCp?: number): number {
  if (cp === 0x200d || cp === 0xfe0e || cp === 0xfe0f || (cp >= 0x0300 && cp <= 0x036f)) {
    return 0;
  }
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) {
    return 0;
  }
  // Nerd Font Private Use Area glyphs occupy 1 cell when followed by an explicit space.
  if (
    (cp >= 0xe000 && cp <= 0xf8ff) ||
    (cp >= 0xf0000 && cp <= 0xffffd) ||
    (cp >= 0x100000 && cp <= 0x10fffd)
  ) {
    return 1;
  }
  if (nextCp === 0xfe0f && cp >= 0x2600 && cp <= 0x27bf) {
    return 2;
  }
  if (
    cp === 0x2705 ||
    cp === 0x270b ||
    cp === 0x26aa ||
    cp === 0x26d4 ||
    (cp >= 0x1f300 && cp <= 0x1faff) ||
    (cp >= 0x1100 && cp <= 0x115f) ||
    (cp >= 0x2e80 && cp <= 0x303e) ||
    (cp >= 0x3040 && cp <= 0x33bf) ||
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0xa4cf) ||
    (cp >= 0xac00 && cp <= 0xd7a3) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0xff01 && cp <= 0xff60)
  ) {
    return 2;
  }
  return 1;
}

export function visibleWidth(s: string): number {
  const plain = s.replace(/\x1b\[[0-9;]*m/g, "");
  const cps = Array.from(plain, (ch) => ch.codePointAt(0) ?? 0);
  let total = 0;
  for (let i = 0; i < cps.length; i++) {
    total += codePointWidth(cps[i], cps[i + 1]);
  }
  return total;
}

export function truncateAnsi(s: string, maxCols: number): string {
  if (maxCols <= 0) return "";
  if (visibleWidth(s) <= maxCols) return s;
  let cols = 0;
  let out = "";
  let i = 0;
  let sawAnsi = false;
  while (i < s.length) {
    if (s.charCodeAt(i) === 0x1b && s[i + 1] === "[") {
      const end = s.indexOf("m", i + 2);
      if (end !== -1) {
        out += s.slice(i, end + 1);
        i = end + 1;
        sawAnsi = true;
        continue;
      }
    }
    const cp = s.codePointAt(i) ?? 0;
    const chLen = cp > 0xffff ? 2 : 1;
    const nextIdx = i + chLen;
    const nextCp =
      nextIdx < s.length && s.charCodeAt(nextIdx) !== 0x1b ? s.codePointAt(nextIdx) : undefined;
    const w = codePointWidth(cp, nextCp);
    if (cols + w > maxCols) break;
    out += s.slice(i, nextIdx);
    cols += w;
    i = nextIdx;
  }
  if (sawAnsi && colorEnabled()) out += "\x1b[0m";
  return out;
}

export function normalizeModel(id?: string, displayName?: string): string {
  let raw = (id && id.trim()) || (displayName && displayName.trim()) || "";
  if (!raw) return "";
  if (displayName && /^gemini\b/i.test(displayName.trim())) {
    raw = displayName.trim();
  }
  const slash = raw.lastIndexOf("/");
  if (slash !== -1 && slash + 1 < raw.length) {
    raw = raw.slice(slash + 1);
  }
  raw = raw
    .replace(/\[[^\]]*\]$/g, "")
    .replace(/\s*\((?:1m\s*context|low|medium|med|high|extra|xhigh|max|minimal|min)\)\s*$/i, "")
    .trim()
    .toLowerCase();
  for (const prefix of ["claude ", "claude-", "gemini 4 ", "gemini-4-", "gemini ", "gemini-"]) {
    if (raw.startsWith(prefix)) {
      raw = raw.slice(prefix.length);
      break;
    }
  }
  raw = raw.replace(/\s+/g, "-").replace(/[-@]\d{8}$/, "");
  raw = raw.replace(/^([a-z][a-z0-9-]*?)-(\d{1,2})-(\d{1,2})$/, "$1-$2.$3");
  return raw;
}

export function normalizeEffort(raw?: string): { label: string; hex?: string; dim?: boolean; bold?: boolean } | null {
  if (!raw) return null;
  const clean = raw.trim().toLowerCase();
  if (!clean || clean === "off" || clean === "none") return null;
  if (clean === "minimal" || clean === "min") return { label: "min", dim: true };
  if (clean === "low") return { label: "low", dim: true };
  if (clean === "medium" || clean === "med") return { label: "med", hex: "#56b6c2" };
  if (clean === "high") return { label: "high", hex: "#e0a020" };
  if (clean === "extra" || clean === "xhigh" || clean === "very_high") {
    return { label: "xhigh", hex: "#9d6bf0", bold: true };
  }
  if (clean === "max") return { label: "max", hex: "#9d6bf0", bold: true };
  return { label: clean, dim: true };
}

export function formatWindowSize(tokens?: number): string {
  if (!tokens || tokens <= 0) return "";
  if (tokens >= 1_000_000) {
    const m10 = Math.round((tokens / 1_000_000) * 10);
    return m10 % 10 === 0 ? `${m10 / 10}M` : `${(m10 / 10).toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${Math.round(tokens / 1_000)}k`;
  }
  return `${Math.round(tokens)}`;
}

export function renderContextSegment(percent: number, windowTokens?: number): string {
  const clamped = Math.max(0, Math.min(100, percent));
  const pctInt = Math.round(clamped);
  const steps = Math.max(0, Math.min(16, Math.round((clamped / 100) * 16)));
  const full = Math.floor(steps / 2);
  const half = steps % 2;
  const empty = 8 - full - half;
  const fillText = "\u2501".repeat(full) + (half ? "\u2578" : "");
  const trackText = "\u2500".repeat(empty);
  const [hex, bold] =
    pctInt >= 80 ? ["#e5484d", true] : pctInt >= 60 ? ["#e0a020", false] : ["#73daca", false];
  const bar = fg(fillText, hex, bold) + dim(trackText);
  const pct = fg(`${pctInt}%`, hex, bold);
  const win = formatWindowSize(windowTokens);
  return win ? `${bar} ${pct}${dim(`/${win}`)}` : `${bar} ${pct}`;
}

function normalizeParent(raw?: string): string {
  if (!raw) return "";
  const trimmed = raw.trim().replace(/^\u2191\s*/, "").trim();
  return trimmed.startsWith("hc:") ? trimmed.slice(3) : trimmed;
}

export function normalizeTerminalKey(raw?: string): string {
  if (!raw) return "";
  const trimmed = raw.trim();
  if (trimmed.startsWith("rex:")) {
    const rest = trimmed.slice(4);
    const slash = rest.indexOf("/");
    if (slash !== -1 && rest.slice(slash + 1).startsWith("block:")) {
      return rest.slice(slash + 1);
    }
    return rest;
  }
  return trimmed.startsWith("hc:") ? trimmed.slice(3) : trimmed;
}

export function parseThemeToml(text: string): ThemeColors {
  const out: ThemeColors = {
    ...DEFAULT_THEME,
    projectColors: {},
  };
  let section = "";
  let uacText: string | undefined;
  let uacIcon: string | undefined;
  let baseSet = "nerd";
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.replace(/#.*$/, "").trim();
    if (!line) continue;
    const secMatch = line.match(/^\[([^\]]+)\]$/);
    if (secMatch) {
      section = secMatch[1].trim();
      continue;
    }
    const kv = line.match(/^([A-Za-z0-9_.-]+)\s*=\s*"([^"]*)"/);
    if (!kv) continue;
    const [, key, val] = kv;
    if (section === "symbols") {
      if (key === "set" && (val === "nerd" || val === "emoji")) baseSet = val;
      if (key === "uac_text") uacText = val;
    } else if (section === "symbols.icons") {
      if (key === "uac") uacIcon = val;
    } else if (section === "symbols.colors" && parseHex(val)) {
      if (key === "pi") out.pi = val;
      if (key === "uac") out.uac = val;
      if (key === "notes") out.notes = val;
      if (key === "decisions") out.decisions = val;
      if (key === "waiting") out.waiting = val;
    } else if (section === "symbols.project_colors" && parseHex(val)) {
      out.projectColors[key.toLowerCase()] = val;
    }
  }
  if (uacText !== undefined || uacIcon !== undefined) {
    const word = uacText ?? "UAC";
    let icon = uacIcon;
    if (icon === undefined) {
      icon = /[^\x00-\x7f]/.test(word) ? "" : baseSet === "emoji" ? "\u2622\ufe0f" : "\u{f0768}";
    }
    out.uacLabel = icon ? `${icon} ${word}` : word;
  }
  return out;
}

export function renderPiStatusline(opts: {
  width: number;
  modelId?: string;
  modelName?: string;
  thinkingLevel?: string;
  contextPercent?: number | null;
  contextWindow?: number;
  gitBranch?: string | null;
  facts?: TerminalFacts | null;
  theme?: ThemeColors;
}): string {
  const theme = opts.theme ?? DEFAULT_THEME;
  const sep = dim(" \u00b7 ");
  const leftParts: string[] = [];

  const model = normalizeModel(opts.modelId, opts.modelName);
  const effort = normalizeEffort(opts.thinkingLevel || opts.facts?.effort);
  if (model) {
    let seg = fg(model, theme.pi, true);
    if (effort) {
      const styledEffort = effort.dim
        ? dim(effort.label)
        : fg(effort.label, effort.hex ?? "#56b6c2", Boolean(effort.bold));
      seg += ` ${styledEffort}`;
    }
    leftParts.push(seg);
  }

  if (typeof opts.contextPercent === "number" && Number.isFinite(opts.contextPercent)) {
    leftParts.push(renderContextSegment(opts.contextPercent, opts.contextWindow));
  }

  if (opts.gitBranch) {
    let gitSeg = fg(`\ue0a0 ${opts.gitBranch}`, "#bb9af7");
    const glyph = opts.facts?.git?.trim();
    if (glyph) {
      gitSeg += ` ${fg(glyph, glyph === "\u2713" ? "#45922a" : "#f07830")}`;
    }
    leftParts.push(gitSeg);
  }

  const rightParts: string[] = [];
  const facts = opts.facts;
  if (facts) {
    if (facts.role === "uac") {
      const uacText = facts.uac?.trim() || theme.uacLabel;
      rightParts.push(fg(uacText, theme.uac, true));
      if (facts.notes?.trim()) rightParts.push(fg(facts.notes.trim(), theme.notes));
      if (facts.decisions?.trim()) rightParts.push(fg(facts.decisions.trim(), theme.decisions));
      if (facts.waiting?.trim()) rightParts.push(fg(facts.waiting.trim(), theme.waiting));
      if (facts.mail?.trim()) rightParts.push(fg(facts.mail.trim(), "#e0a020", true));
    } else if (facts.role === "uber") {
      rightParts.push(fg("uber", theme.uac, true));
      if (facts.mail?.trim()) rightParts.push(fg(facts.mail.trim(), "#e0a020", true));
    } else {
      const bead = facts.bead?.trim();
      if (bead) {
        const projKey = (facts.project ?? "").trim().toLowerCase();
        const beadColor = theme.projectColors[projKey] ?? "#2ac3de";
        rightParts.push(fg(bead, beadColor));
      }
      const parent = normalizeParent(facts.parent);
      if (parent) {
        rightParts.push(dim(`\u2191${parent}`));
      }
      if (facts.mail?.trim()) {
        rightParts.push(fg(facts.mail.trim(), "#e0a020", true));
      }
    }
  }

  const left = leftParts.join(sep);
  const right = rightParts.join(sep);
  if (!right) {
    return truncateAnsi(left, opts.width);
  }
  if (!left) {
    return truncateAnsi(right, opts.width);
  }
  const lw = visibleWidth(left);
  const rw = visibleWidth(right);
  if (opts.width > 0 && lw + 3 + rw <= opts.width) {
    return `${left}${" ".repeat(opts.width - lw - rw)}${right}`;
  }
  return truncateAnsi(`${left}${sep}${right}`, opts.width);
}

function xdgDir(envKey: string, fallbackRel: string): string | null {
  const val = process.env[envKey];
  if (val && val.startsWith("/")) return val;
  const home = process.env.HOME;
  if (home && home.startsWith("/")) return join(home, fallbackRel);
  return null;
}

async function resolveTerminalKey(configRoot: string | null): Promise<string> {
  const hc = process.env.HC_TERMINAL_ID?.trim() ?? "";
  const rex = process.env.REX_BLOCK?.trim() ?? "";
  if (hc && rex && configRoot) {
    try {
      const muxToml = await readFile(join(configRoot, "vega/mux.toml"), "utf8");
      if (/^\s*backend\s*=\s*"rex"/m.test(muxToml)) {
        return normalizeTerminalKey(rex);
      }
    } catch {
      // Missing mux.toml defaults to hc.
    }
  }
  return normalizeTerminalKey(hc || rex);
}

function extractFactsFromInventory(raw: unknown, key: string): TerminalFacts | null {
  if (!raw || typeof raw !== "object" || !Array.isArray((raw as { terminals?: unknown }).terminals)) {
    return null;
  }
  for (const item of (raw as { terminals: Array<Record<string, unknown>> }).terminals) {
    if (!item || item.state !== "Live") continue;
    const id = item.id as { id?: string; machine?: string | null; backend?: string } | undefined;
    if (!id || typeof id.id !== "string") continue;
    const itemKey = normalizeTerminalKey(id.id);
    if (itemKey !== key) continue;
    const meta = (item.meta && typeof item.meta === "object" ? item.meta : {}) as Record<string, string>;
    const parentObj = item.parent as { id?: string; machine?: string | null } | null | undefined;
    const rawParent =
      meta["vega.parent"] ||
      meta["parent.id"] ||
      (parentObj?.id ? (parentObj.machine ? `${parentObj.machine}/${parentObj.id}` : parentObj.id) : "");
    const bead = (meta["vega.bead"] ?? "").trim();
    const parent = normalizeParent(rawParent);
    let role = (meta["vega.role"] ?? "").trim();
    if (!role && (bead || parent)) role = "sentinel";
    return {
      role,
      project: (meta["vega.project"] ?? "").trim(),
      bead,
      parent,
      mail: (meta["vega.mail"] ?? "").trim(),
      git: (meta["vega.git"] ?? "").trim(),
      effort: (meta["vega.effort"] ?? "").trim(),
      uac: (meta["vega.uac"] ?? "").trim(),
      notes: (meta["vega.notes"] ?? "").trim(),
      decisions: (meta["vega.decisions"] ?? "").trim(),
      waiting: (meta["vega.waiting"] ?? "").trim(),
    };
  }
  return null;
}

export default function (pi: ExtensionAPI) {
  let activeCtx: ExtensionContext | null = null;
  let cleanup = () => {};

  const stopWatching = () => {
    const fn = cleanup;
    cleanup = () => {};
    fn();
  };

  pi.on("model_select", (_event, ctx) => {
    activeCtx = ctx;
  });
  pi.on("agent_start", (_event, ctx) => {
    activeCtx = ctx;
  });
  pi.on("agent_end", (_event, ctx) => {
    activeCtx = ctx;
  });
  pi.on("session_shutdown", () => {
    stopWatching();
    activeCtx = null;
  });

  pi.on("session_start", (_event, ctx) => {
    stopWatching();
    if (!ctx.hasUI || (ctx.mode && ctx.mode !== "tui")) return;
    activeCtx = ctx;

    const stateRoot = xdgDir("XDG_STATE_HOME", ".local/state");
    const configRoot = xdgDir("XDG_CONFIG_HOME", ".config");
    const vegaStateDir = stateRoot ? join(stateRoot, "vega") : null;
    const themePath = configRoot ? join(configRoot, "vega/theme.toml") : null;

    let cachedFacts: TerminalFacts | null = null;
    let cachedTheme: ThemeColors = DEFAULT_THEME;
    let disposed = false;
    let debounceTimer: ReturnType<typeof setTimeout> | null = null;
    let onChanged = () => {};
    const watchers: FSWatcher[] = [];

    const loadFacts = async () => {
      if (disposed) return;
      if (themePath) {
        try {
          cachedTheme = parseThemeToml(await readFile(themePath, "utf8"));
        } catch {
          cachedTheme = DEFAULT_THEME;
        }
      }
      if (!vegaStateDir) return;
      const key = await resolveTerminalKey(configRoot);
      if (!key) {
        cachedFacts = null;
        onChanged();
        return;
      }
      let next: TerminalFacts | null = null;
      let loadedProjection = false;
      try {
        const raw = JSON.parse(await readFile(join(vegaStateDir, "statusline.json"), "utf8"));
        if (raw && typeof raw === "object" && raw.terminals && typeof raw.terminals === "object") {
          loadedProjection = true;
          next = (raw.terminals as Record<string, TerminalFacts>)[key] ?? null;
        }
      } catch {
        // Fall back to mux/inventory.json when statusline.json is absent.
      }
      if (!loadedProjection) {
        try {
          const inv = JSON.parse(await readFile(join(vegaStateDir, "mux/inventory.json"), "utf8"));
          next = extractFactsFromInventory(inv, key);
        } catch {
          next = null;
        }
      }
      if (!disposed) {
        cachedFacts = next;
        onChanged();
      }
    };

    const scheduleReload = () => {
      if (disposed) return;
      if (debounceTimer) clearTimeout(debounceTimer);
      debounceTimer = setTimeout(() => {
        debounceTimer = null;
        void loadFacts();
      }, 80);
    };

    const tryWatchDir = (dir: string, match: (filename: string) => boolean) => {
      try {
        const w = watch(dir, (_eventType, filename) => {
          if (!filename || match(String(filename))) {
            scheduleReload();
          }
        });
        w.on("error", () => {});
        watchers.push(w);
      } catch {
        // Directory may not exist if vegad has never run on this host.
      }
    };

    if (vegaStateDir) {
      tryWatchDir(vegaStateDir, (f) => f.startsWith("statusline.json") || f.startsWith(".statusline"));
      tryWatchDir(join(vegaStateDir, "mux"), (f) => f.startsWith("inventory.json"));
    }
    if (themePath) {
      tryWatchDir(dirname(themePath), (f) => f.startsWith("theme.toml"));
    }
    void loadFacts();

    let unsubBranch = () => {};
    cleanup = () => {
      if (disposed) return;
      disposed = true;
      if (debounceTimer) {
        clearTimeout(debounceTimer);
        debounceTimer = null;
      }
      unsubBranch();
      unsubBranch = () => {};
      for (const w of watchers.splice(0)) {
        try {
          w.close();
        } catch {
          // Ignore close errors.
        }
      }
    };

    ctx.ui.setFooter((tui, _theme, footerData) => {
      onChanged = () => tui.requestRender();
      unsubBranch();
      unsubBranch = footerData.onBranchChange(() => tui.requestRender());

      let usageKey = "";
      let cachedUsage: ReturnType<ExtensionContext["getContextUsage"]>;

      return {
        invalidate() {
          usageKey = "";
        },
        dispose() {
          stopWatching();
        },
        render(width: number): string[] {
          const cur = activeCtx ?? ctx;
          const sm = cur.sessionManager as
            | { getSessionId?: () => string; getEntryCount?: () => number; getLeafId?: () => string | null }
            | undefined;
          const nextKey =
            sm?.getSessionId && sm?.getEntryCount
              ? `${sm.getSessionId()}:${sm.getEntryCount()}:${sm.getLeafId?.() ?? ""}:${cur.model?.id ?? ""}`
              : "";
          if (!nextKey || nextKey !== usageKey) {
            cachedUsage = cur.getContextUsage?.();
            usageKey = nextKey;
          }
          const thinking =
            cur.thinkingLevel ??
            (typeof (pi as unknown as { getThinkingLevel?: () => string }).getThinkingLevel === "function"
              ? (pi as unknown as { getThinkingLevel: () => string }).getThinkingLevel()
              : undefined);
          const line = renderPiStatusline({
            width,
            modelId: cur.model?.id,
            modelName: cur.model?.name,
            thinkingLevel: thinking,
            contextPercent: cachedUsage?.percent,
            contextWindow: cachedUsage?.contextWindow ?? cur.model?.contextWindow,
            gitBranch: footerData.getGitBranch(),
            facts: cachedFacts,
            theme: cachedTheme,
          });
          return [line];
        },
      };
    });
  });
}
