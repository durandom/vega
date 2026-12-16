// Managed by vega config (pi.hooks); restart pi after applying.
import type { ExtensionAPI, ExtensionContext } from "@earendil-works/pi-coding-agent";
import { spawn } from "node:child_process";

const MUX_BIN = "vega-mux";

// Telemetry must never interrupt a turn, including when a helper ignores TERM
// or leaves inherited pipes open. Resolve at the deadline independently of close.
function state(payload: Record<string, unknown>): Promise<void> {
  return new Promise((resolve) => {
    let child: ReturnType<typeof spawn>;
    let timer: ReturnType<typeof setTimeout>;
    const finish = () => {
      clearTimeout(timer);
      resolve();
    };
    try {
      child = spawn(MUX_BIN, ["hook", "state"], {
        stdio: ["pipe", "ignore", "ignore"],
        timeout: 5000,
        killSignal: "SIGKILL",
      });
      timer = setTimeout(() => {
        try {
          child.kill("SIGKILL");
          child.stdin?.destroy();
        } catch {
          // Killing an already vanished helper can fail on some runtimes.
        } finally {
          finish();
        }
      }, 5000);
      child.on("error", finish);
      child.on("close", finish);
      child.stdin?.on("error", finish);
      child.stdin?.end(JSON.stringify(payload));
    } catch {
      finish();
    }
  });
}

export default function (pi: ExtensionAPI) {
  let lastAssistantMessage = "";
  const report = (event: string, ctx: ExtensionContext, extra = {}) => {
    try {
      return state({
        hook_event_name: event,
        session_id: ctx.sessionManager.getSessionId(),
        cwd: ctx.cwd,
        ...extra,
      });
    } catch {
      // Session metadata and helper failures are both best-effort.
    }
  };
  pi.on("session_start", (event, ctx) => {
    lastAssistantMessage = "";
    return report("SessionStart", ctx, { source: event.reason });
  });
  // agent_start also covers extension-triggered runs, without copying prompts.
  pi.on("agent_start", (_event, ctx) => report("UserPromptSubmit", ctx));
  pi.on("agent_end", (event) => {
    lastAssistantMessage = "";
    for (const message of [...event.messages].reverse()) {
      if (message.role !== "assistant") continue;
      lastAssistantMessage = message.content
        .filter((part) => part.type === "text")
        .map((part) => part.text).join("\n");
      break;
    }
  });
  // agent_end can precede retries/compaction; settled is the actual idle edge.
  pi.on("agent_settled", (_event, ctx) =>
    report("Stop", ctx, { last_assistant_message: lastAssistantMessage }));
  pi.on("session_shutdown", (_event, ctx) => report("SessionEnd", ctx));
  // Pi has no built-in dialog/question tool. UI prompt notifications cannot
  // deny a prompt, so there is no ask-parent interception here.
}
