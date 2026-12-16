import assert from "node:assert/strict";
import { test } from "node:test";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import extension, {
  normalizeModel,
  parseThemeToml,
  renderPiStatusline,
  visibleWidth,
} from "../config/pi/extensions/vega-statusline.ts";

function setupHandlers() {
  const events = {};
  extension({
    on(name, fn) {
      events[name] = fn;
    },
  });
  return events;
}

test("Pi statusline normalizes models and renders Variant C sentinel and UAC rows", () => {
  const oldNoColor = process.env.NO_COLOR;
  process.env.NO_COLOR = "1";
  try {
    assert.equal(normalizeModel("anthropic/claude-sonnet-4-6"), "sonnet-4.6");
    assert.equal(normalizeModel("claude-opus-4-6-20260301"), "opus-4.6");
    assert.equal(normalizeModel("glm-5.3"), "glm-5.3");
    assert.equal(normalizeModel("MODEL_M26", "Gemini 4 Carbon (Medium)"), "carbon");

    const sentinel = renderPiStatusline({
      width: 84,
      modelId: "claude-opus-4-6",
      thinkingLevel: "high",
      contextPercent: 71,
      contextWindow: 1_000_000,
      gitBranch: "feat-api",
      facts: {
        role: "sentinel",
        project: "vega",
        bead: "vega-105f.1",
        parent: "↑ t6p",
        mail: "✉ 2",
        git: "●",
      },
    });
    assert.equal(visibleWidth(sentinel), 84);
    assert.ok(sentinel.startsWith("opus-4.6 high · ━━━━━╸── 71%/1M · \ue0a0 feat-api ●   "), sentinel);
    assert.ok(sentinel.endsWith("vega-105f.1 · ↑t6p · ✉ 2"), sentinel);

    const theme = parseThemeToml(`
[symbols]
uac_text = "u▲c"
[symbols.icons]
uac = ""
[symbols.colors]
uac = "#e5484d"
`);
    const uac = renderPiStatusline({
      width: 80,
      modelId: "fable-5.2",
      thinkingLevel: "medium",
      contextPercent: 31,
      contextWindow: 200_000,
      gitBranch: "main",
      facts: {
        role: "uac",
        notes: "\u{f01ee} 1",
        decisions: "\u{f05d1} 1",
        waiting: "\u{f256} 2",
        git: "✓",
      },
      theme,
    });
    assert.equal(visibleWidth(uac), 80);
    assert.ok(uac.startsWith("fable-5.2 med · ━━╸───── 31%/200k · \ue0a0 main ✓"), uac);
    assert.ok(uac.endsWith("u▲c · \u{f01ee} 1 · \u{f05d1} 1 · \u{f256} 2"), uac);
  } finally {
    if (oldNoColor === undefined) delete process.env.NO_COLOR;
    else process.env.NO_COLOR = oldNoColor;
  }
});

test("Pi setFooter extension guards non-TUI modes, reads statusline.json + inventory fallback, and spawns zero child processes", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "vega-pi-statusline-"));
  const stateDir = join(dir, "state");
  const configDir = join(dir, "config");
  mkdirSync(join(stateDir, "vega/mux"), { recursive: true });
  mkdirSync(join(configDir, "vega"), { recursive: true });

  const oldEnv = {
    HOME: process.env.HOME,
    XDG_STATE_HOME: process.env.XDG_STATE_HOME,
    XDG_CONFIG_HOME: process.env.XDG_CONFIG_HOME,
    HC_TERMINAL_ID: process.env.HC_TERMINAL_ID,
    NO_COLOR: process.env.NO_COLOR,
  };
  process.env.HOME = dir;
  process.env.XDG_STATE_HOME = stateDir;
  process.env.XDG_CONFIG_HOME = configDir;
  process.env.HC_TERMINAL_ID = "t2nv";
  process.env.NO_COLOR = "1";

  let spawned = 0;
  t.mock.method(childProcess, "spawn", () => {
    spawned++;
    throw new Error("must not spawn child processes");
  });
  syncBuiltinESMExports();

  try {
    const h = setupHandlers();

    // Non-UI / print / json modes are strict no-ops.
    let footerRegistered = false;
    h.session_start(
      {},
      {
        hasUI: false,
        mode: "print",
        ui: {
          setFooter() {
            footerRegistered = true;
          },
        },
      },
    );
    assert.equal(footerRegistered, false);

    // Seed inventory.json fallback first (no statusline.json yet).
    writeFileSync(
      join(stateDir, "vega/mux/inventory.json"),
      JSON.stringify({
        schema: 1,
        terminals: [
          {
            id: { backend: "hc", machine: null, id: "t2nv" },
            state: "Live",
            parent: { backend: "hc", machine: null, id: "t6p" },
            meta: {
              "vega.bead": "vega-fallback",
              "vega.git": "●",
            },
          },
        ],
      }),
    );

    let footerFactory;
    let renderRequests = 0;
    let branchCallback;
    let branchUnregistered = false;
    let currentBranch = "main";
    const ctx = {
      hasUI: true,
      mode: "tui",
      cwd: dir,
      model: { id: "glm-5.3", name: "GLM 5.3", contextWindow: 200_000 },
      thinkingLevel: "medium",
      sessionManager: {
        getSessionId: () => "s1",
        getEntryCount: () => 4,
        getLeafId: () => "l1",
      },
      getContextUsage: () => ({ tokens: 76_000, contextWindow: 200_000, percent: 38 }),
      ui: {
        setFooter(fn) {
          footerFactory = fn;
        },
      },
    };

    h.session_start({}, ctx);
    assert.equal(typeof footerFactory, "function");
    const component = footerFactory(
      {
        requestRender() {
          renderRequests++;
        },
      },
      {},
      {
        getGitBranch: () => currentBranch,
        getExtensionStatuses: () => new Map(),
        getAvailableProviderCount: () => 1,
        onBranchChange(cb) {
          branchCallback = cb;
          return () => {
            branchUnregistered = true;
          };
        },
      },
    );

    // Allow async initial loadFacts() to settle.
    await new Promise((r) => setTimeout(r, 40));
    assert.ok(renderRequests >= 1);
    const [fallbackLine] = component.render(80);
    assert.ok(fallbackLine.includes("glm-5.3 med · ━━━───── 38%/200k · \ue0a0 main ●"), fallbackLine);
    assert.ok(fallbackLine.endsWith("vega-fallback · ↑t6p"), fallbackLine);

    // Write statusline.json and verify watcher reloads into projected facts.
    const before = renderRequests;
    writeFileSync(
      join(stateDir, "vega/statusline.json"),
      JSON.stringify({
        schema: 1,
        at: Date.now(),
        terminals: {
          t2nv: {
            role: "sentinel",
            project: "vega",
            bead: "vega-m7q6m",
            parent: "t6p",
            mail: "✉ 1",
            git: "✓",
          },
        },
      }),
    );
    await new Promise((r) => setTimeout(r, 180));
    assert.ok(renderRequests > before);
    currentBranch = "vega-m7q6m-statusline";
    branchCallback();
    const [liveLine] = component.render(92);
    assert.equal(visibleWidth(liveLine), 92);
    assert.ok(liveLine.includes("\ue0a0 vega-m7q6m-statusline ✓"), liveLine);
    assert.ok(liveLine.endsWith("vega-m7q6m · ↑t6p · ✉ 1"), liveLine);

    component.dispose();
    assert.equal(branchUnregistered, true);
    h.session_shutdown({}, ctx);
    assert.equal(spawned, 0);
  } finally {
    t.mock.restoreAll();
    syncBuiltinESMExports();
    for (const [k, v] of Object.entries(oldEnv)) {
      if (v === undefined) delete process.env[k];
      else process.env[k] = v;
    }
    rmSync(dir, { recursive: true, force: true });
  }
});
