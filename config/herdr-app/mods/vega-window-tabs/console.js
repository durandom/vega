import { div } from "gpui-kit";
import { h_flex } from "gpui-base";
import { exec, shared, setShared, openOverlay, closeOverlay, props, theme, notify, terminals, run } from "herdr";

// io stays excluded until herdr-core #437 is fixed (remote connect can start session 0).
export const CONSOLE_MACHINES = ["proteus", "ganymede", "puck", "rhea"];
// "popup" (keyboard focus, fixed top) or "window" (draggable, click to type: herdr-app #781).
export const CONSOLE_KIND = "popup";
const CONSOLE_STATE = "vega.console.overlay";
const CONSOLE_SESSION = `${Date.now()}-${Math.random()}`;

// Run ON the chosen machine: its local inventory is authoritative even when another
// Mac has just connected. A host-side lock makes simultaneous opens from Macs reuse
// one shell. Preserve the old console profile's labels to adopt its existing shells.
export const consoleShell = `import fcntl,json,pathlib,subprocess,sys
machine=sys.argv[1]
lockdir=pathlib.Path.home()/'.local/state/vega'
lockdir.mkdir(parents=True,exist_ok=True)
with (lockdir/'console-shell.lock').open('a') as lock:
 try: fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
 except BlockingIOError: sys.exit('Console is opening on this machine; retry Cmd-K')
 def hc(args):
  p=subprocess.run(['hc',*args],capture_output=True,text=True,timeout=20)
  if p.returncode: raise RuntimeError(p.stdout or p.stderr or 'hc failed')
  return json.loads(p.stdout)
 labels=['--label','vega.window=console','--label','vega.window.slot='+machine+'-shell']
 rows=hc(['ls','--json',*labels])['terminals']
 rows=[t for t in rows if t.get('state')=='live' and '/' not in t.get('address','')]
 if len(rows)>1: sys.exit('Multiple console shells on '+machine+'; inspect hc ls --label vega.window=console')
 t=rows[0] if rows else hc(['run','--keep','--json','--bg','--no-parent','--no-notify','--cwd',str(pathlib.Path.home()),'--name',machine+'-shell',*labels,'--'])
 address=t.get('address','')
 if not address or '/' in address: sys.exit('Invalid local console terminal address')
 print(json.dumps({'address':machine+'/'+address}))`;

export function consoleClosed(overlay) {
  const state = shared(CONSOLE_STATE);
  if (overlay && state?.id === overlay) setShared(CONSOLE_STATE, null);
}

async function showConsole(machine, mod, previous) {
  if (!CONSOLE_MACHINES.includes(machine)) return;
  const request = `${Date.now()}-${Math.random()}`;
  const state = { session: previous?.session ?? CONSOLE_SESSION, request, id: previous?.id ?? null, terminal: previous?.terminal ?? null, machine };
  setShared(CONSOLE_STATE, state);
  try {
    const result = await exec("python3", ["-c", consoleShell, machine], { on: machine, timeout: 30000 });
    if (result.code !== 0) throw new Error(result.stderr || result.stdout || "Shell unavailable");
    const { address } = JSON.parse(result.stdout);
    if (typeof address !== "string" || !new RegExp(`^${machine}/t[0-9A-Za-z]+$`).test(address)) throw new Error("Invalid console terminal address");
    // Cmd-K/close while connecting cancels showing it; the keep shell remains reusable.
    if (shared(CONSOLE_STATE)?.request !== request) return;
    const header = { type: "block", size: { px: 44 }, content: { mod, props: { consoleMachine: machine } } };
    const body = { type: "block", size: { weight: 1 }, content: { terminal: address } };
    const layout = { type: "column", children: [header, body] };
    // Popup takes the keyboard but cannot be dragged; window drags but needs a
    // click to type until herdr-app #781 lands. Flip CONSOLE_KIND to switch.
    const spec = CONSOLE_KIND === "window"
      // Window overlays ignore the popup top anchor: first open is centered;
      // the key preserves the dropped position, including across machine switches.
      ? { kind: "window", key: "vega-console", width: 0.8, height: 0.5, layout }
      // at:"top" is supported by the runtime (window.rs render_overlays); herdr.d.ts does not declare it.
      : { kind: "popup", frame: "none", key: "vega-console", width: 0.8, height: 0.5, at: "top", offset: 0, layout };
    // A keyed window replaces itself in place. A popup replacement closes the old
    // one FIRST: closing a modal overlay gives the keyboard back to the frame of
    // the newest one (window.rs remove_overlay/restore_focus), not its terminal;
    // opening a popup focuses its first terminal itself.
    if (CONSOLE_KIND !== "window" && previous?.id) {
      setShared(CONSOLE_STATE, { ...state, id: null });
      closeOverlay(previous.id);
    }
    // @ts-ignore at:"top" is supported by the runtime, see above.
    const id = openOverlay(spec);
    setShared(CONSOLE_STATE, { ...state, id, terminal: address });
    setShared("vega.console.machine", machine);
  } catch (error) {
    if (shared(CONSOLE_STATE)?.request !== request) return;
    setShared(CONSOLE_STATE, previous ?? null);
    notify({ title: `Console: ${machine}`, body: String(error), level: "error" });
  }
}

export async function toggleConsole(mod) {
  const previous = shared(CONSOLE_STATE);
  if (previous?.session === CONSOLE_SESSION) {
    setShared(CONSOLE_STATE, null);
    if (previous.id) closeOverlay(previous.id);
    return;
  }
  const saved = shared("vega.console.machine");
  await showConsole(CONSOLE_MACHINES.includes(saved) ? saved : "proteus", mod, null);
}

// No overlay key context exists in herdr-app: dedicated global bindings leave
// normal tab/space keys untouched. Only the opener listens, never header copies.
export function consoleCommand(command, mod, cx) {
  if (command === "console-next" || command === "console-prev") {
    const previous = shared(CONSOLE_STATE);
    const direction = command === "console-next" ? 1 : -1;
    if (previous?.session === CONSOLE_SESSION) {
      const index = CONSOLE_MACHINES.indexOf(previous.machine);
      const machine = CONSOLE_MACHINES[(index + direction + CONSOLE_MACHINES.length) % CONSOLE_MACHINES.length];
      cx.spawn(async () => { await showConsole(machine, mod, previous); });
    } else {
      run(direction === 1 ? "agent.next" : "agent.prev");
    }
    return true;
  }
  const match = /^console-([1-4])$/.exec(command);
  if (!match) return false;
  const previous = shared(CONSOLE_STATE);
  const machine = CONSOLE_MACHINES[Number(match[1]) - 1];
  if (previous?.session === CONSOLE_SESSION && previous.machine !== machine) {
    cx.spawn(async () => { await showConsole(machine, mod, previous); });
  }
  return true;
}

export function renderConsole(mod) {
  const p = props(), t = theme();
  const button = (id, label, action) => div().id(id).px(12).h_full().flex().gap(8).items_center().rounded(6)
    .cursor_pointer().hover(s => s.bg(t.hover))
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .on_click((_e, cx) => { cx.stop_propagation(); action(cx); }).child(label);
  // Use the opaque theme surface. The native overlay frame supplies its border,
  // rounded corners and shadow; terminal alpha still follows the current window.
  const bar = h_flex().size_full().p(6).gap(4).bg(t.background).text_color(t.foreground)
    .border_b_1().border_color(t.border).text_size(12);
  const live = terminals();
  for (const [index, machine] of CONSOLE_MACHINES.entries()) {
    const glyph = live.find(row => row.address.startsWith(`${machine}/`) && row.labels?.["vega.host"])?.labels["vega.host"];
    bar.child(button(`console-${machine}`, glyph ? `${glyph} ${machine}` : machine, cx => {
      const previous = shared(CONSOLE_STATE);
      if (previous?.id !== p.overlay || previous.machine === machine) return;
      cx.spawn(async () => { await showConsole(machine, mod, previous); });
    }).when(machine === p.consoleMachine, b => b.bg(t.raised).border_b_2().border_color(t.accent))
      .child(div().text_size(10).text_color(t.dim).child(`⌘⌥${index + 1}`)));
  }
  return bar.child(div().flex_1()).child(div().text_size(10).text_color(t.dim).child("⌘[ / ⌘]"))
    .child(button("console-close", "×", () => {
    const previous = shared(CONSOLE_STATE);
    if (previous?.id === p.overlay) setShared(CONSOLE_STATE, null);
    closeOverlay(p.overlay);
  }).tooltip("Close console (Cmd-K); Esc goes to the shell"));
}
