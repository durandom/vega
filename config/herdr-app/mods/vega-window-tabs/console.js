import { terminals } from "./terminals.js";
import { div, svg } from "gpui-kit";
import { h_flex, v_flex } from "gpui-base";
import { exec, shared, setShared, openOverlay, closeOverlay, props, theme, notify, run } from "herdr";

// io stays excluded until herdr-core #437 is fixed.
export const CONSOLE_MACHINES = ["proteus", "ganymede", "puck", "rhea"];
// Window remains draggable but needs a click to type until herdr-app #781.
export const CONSOLE_KIND = "popup";
const CONSOLE_STATE = "vega.console.overlay";
const CONSOLE_SESSION = `${Date.now()}-${Math.random()}`;
const CONSOLE_SIZES = [
  { label: "Compact", width: 0.6, height: 0.4 },
  { label: "Normal", width: 0.8, height: 0.5 },
  { label: "Large", width: 0.9, height: 0.7 },
  { label: "Near full", width: 0.95, height: 0.9 },
];

// All inventory and slot allocation happen on the host under one lock, so Macs
// discover the same tabs and simultaneous adds cannot choose the same slot.
export const consoleShell = `import fcntl,json,pathlib,re,subprocess,sys
machine=sys.argv[1]
action=sys.argv[2] if len(sys.argv)>2 else 'ensure'
slot=sys.argv[3] if len(sys.argv)>3 else machine+'-shell'
lockdir=pathlib.Path.home()/'.local/state/vega'
lockdir.mkdir(parents=True,exist_ok=True)
with (lockdir/'console-shell.lock').open('a') as lock:
 try: fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
 except BlockingIOError: sys.exit('Console is opening on this machine; retry Cmd-K')
 def mux(args):
  p=subprocess.run(['vega','mux',*args],capture_output=True,text=True,timeout=20)
  if p.returncode: raise RuntimeError(p.stdout or p.stderr or 'vega mux failed')
  return json.loads(p.stdout) if p.stdout.strip() else {}
 def number(s):
  if s==machine+'-shell': return 1
  m=re.fullmatch(re.escape(machine)+r'-shell-([2-9]|[1-9][0-9]+)',s)
  return int(m[1]) if m else 0
 rows=mux(['ls','--json'])['terminals']
 tabs=[]
 for t in rows:
  # Metadata and identity are the same vega contract as the UI inventory.
  if t.get('meta',{}).get('vega.window')!='console': continue
  s=t.get('name','')
  ident=t.get('id',{})
  a=ident.get('id','') if ident.get('machine') is None else ''
  if t.get('state')=='Live' and re.fullmatch(r't[0-9A-Za-z]+',a) and number(s):
   tabs.append({'machine':machine,'slot':s,'number':number(s),'address':machine+'/'+a})
 if len({t['slot'] for t in tabs})!=len(tabs): sys.exit('Multiple console shells in one slot on '+machine)
 if action=='add':
  n=max([t['number'] for t in tabs]+[0])+1
  slot=machine+'-shell'+('-'+str(n) if n>1 else '')
 if action in ('ensure','add'):
  if not number(slot): sys.exit('Invalid console slot')
  found=next((t for t in tabs if t['slot']==slot),None)
  if not found:
   t=mux(['run','--keep','--json','--cwd',str(pathlib.Path.home()),'--name',slot,'--meta','vega.window=console','--meta','vega.window.slot='+slot,'--'])
   ident=t.get('id',{})
   a=ident.get('id','') if ident.get('machine') is None else ''
   if not re.fullmatch(r't[0-9A-Za-z]+',a): sys.exit('Invalid local console terminal address')
   found={'machine':machine,'slot':slot,'number':number(slot),'address':machine+'/'+a}
   tabs.append(found)
 elif action=='close':
  found=next((t for t in tabs if t['slot']==slot),None)
  if found: mux(['kill',found['address'].split('/')[1]])
  tabs=[t for t in tabs if t['slot']!=slot]
 elif action!='list': sys.exit('Invalid console action')
 print(json.dumps({'tabs':sorted(tabs,key=lambda t:t['number']),'slot':slot}))`;

async function hostTabs(machine, action = "list", slot = "") {
  const r = await exec("python3", ["-c", consoleShell, machine, action, slot || `${machine}-shell`], { on: machine, timeout: 30000 });
  if (r.code !== 0) throw new Error(r.stderr || r.stdout || "Shell unavailable");
  const data = JSON.parse(r.stdout);
  if (!Array.isArray(data.tabs) || data.tabs.some(t => t.machine !== machine ||
    !new RegExp(`^${machine}-shell(?:-([2-9]|[1-9][0-9]+))?$`).test(t.slot) ||
    !new RegExp(`^${machine}/t[0-9A-Za-z]+$`).test(t.address))) throw new Error("Invalid console inventory");
  return data;
}
function ordered(tabs) {
  return tabs.slice().sort((a, b) => CONSOLE_MACHINES.indexOf(a.machine) - CONSOLE_MACHINES.indexOf(b.machine) || a.number - b.number);
}
function sizeIndex() {
  let saved = shared("vega.console.size");
  try {
    const stored = localStorage.getItem("console-size");
    if (saved != null && stored !== saved) localStorage.setItem("console-size", saved);
    saved ??= stored;
  } catch (_) {}
  const i = CONSOLE_SIZES.findIndex(s => s.label === saved);
  return i < 0 ? 1 : i;
}
export function consoleClosed(overlay) {
  const state = shared(CONSOLE_STATE);
  if (overlay && state?.id === overlay) {
    setShared(CONSOLE_STATE, null);
    if (state.menuId) closeOverlay(state.menuId);
  } else if (overlay && state?.menuId === overlay) setShared(CONSOLE_STATE, { ...state, menuId: null });
}
function present(state, mod) {
  const tab = state.tabs.find(t => t.slot === state.slot);
  if (!tab) return;
  const { width, height } = CONSOLE_SIZES[sizeIndex()];
  const layout = { type: "column", children: [
    { type: "block", size: { px: 44 }, content: { mod, props: { consoleMachine: tab.machine } } },
    { type: "block", size: { weight: 1 }, content: { terminal: tab.address } },
  ] };
  // Closing a popup restores frame focus. Close BEFORE opening its replacement,
  // whose first terminal receives focus automatically (6ba8215d).
  setShared(CONSOLE_STATE, { ...state, id: null });
  if (state.menuId) closeOverlay(state.menuId);
  if (CONSOLE_KIND !== "window" && state.id) closeOverlay(state.id);
  const spec = CONSOLE_KIND === "window"
    ? { kind: "window", key: "vega-console", width, height, layout }
    : { kind: "popup", frame: "none", key: "vega-console", width, height, at: "top", offset: 0, layout };
  // @ts-ignore at:"top" is supported by the runtime.
  const id = openOverlay(spec);
  setShared(CONSOLE_STATE, { ...state, menuId: null, busy: false, id, machine: tab.machine, terminal: tab.address });
  setShared("vega.console.machine", tab.machine);
}
async function changeConsole(mod, previous, action, machine = previous?.machine, slot = previous?.slot) {
  if (previous?.busy) return;
  if (machine && !CONSOLE_MACHINES.includes(machine)) return;
  const request = `${Date.now()}-${Math.random()}`;
  const pending = { ...previous, busy: true, session: previous?.session ?? CONSOLE_SESSION, request };
  setShared(CONSOLE_STATE, pending);
  try {
    let tabs = previous?.tabs ?? [];
    if (action === "open") {
      const inventories = await Promise.allSettled(CONSOLE_MACHINES.map(m => hostTabs(m)));
      if (shared(CONSOLE_STATE)?.request !== request) return;
      tabs = ordered(inventories.flatMap(r => r.status === "fulfilled" ? r.value.tabs : []));
      const unavailable = CONSOLE_MACHINES.filter((_m, i) => inventories[i].status === "rejected");
      if (unavailable.length) notify({ title: "Console", body: `Unavailable hosts: ${unavailable.join(", ")}; reopen to retry discovery`, level: "warning" });
      // Do not guess missing inventory on a disconnected machine. An empty fleet
      // starts just one default shell; other machines are explicit additions.
      if (!tabs.length) tabs = (await hostTabs(machine, "ensure")).tabs;
      slot = tabs.find(t => t.machine === machine)?.slot ?? ordered(tabs)[0].slot;
    } else if (action === "add" || action === "close") {
      if (action === "close" && tabs.length <= 1) { setShared(CONSOLE_STATE, previous); return; }
      const result = await hostTabs(machine, action, slot);
      tabs = [...tabs.filter(t => t.machine !== machine), ...result.tabs];
      if (action === "add") slot = result.slot;
      else slot = tabs.some(t => t.slot === previous.slot) ? previous.slot : ordered(tabs)[0]?.slot;
    }
    if (shared(CONSOLE_STATE)?.request !== request) return;
    present({ ...pending, tabs: ordered(tabs), slot }, mod);
  } catch (error) {
    if (shared(CONSOLE_STATE)?.request !== request) return;
    setShared(CONSOLE_STATE, previous ?? null);
    notify({ title: "Console", body: String(error), level: "error" });
  }
}
export async function toggleConsole(mod) {
  const previous = shared(CONSOLE_STATE);
  if (previous?.session === CONSOLE_SESSION) {
    setShared(CONSOLE_STATE, null);
    if (previous.menuId) closeOverlay(previous.menuId);
    if (previous.id) closeOverlay(previous.id);
    return;
  }
  const saved = shared("vega.console.machine");
  await changeConsole(mod, null, "open", CONSOLE_MACHINES.includes(saved) ? saved : "proteus");
}
export function consoleCommand(command, mod, cx) {
  const cycle = command === "console-next" || command === "console-prev";
  const match = /^console-([1-9])$/.exec(command);
  if (!cycle && !match) return false;
  const state = shared(CONSOLE_STATE), direction = command === "console-next" ? 1 : -1;
  if (state?.session !== CONSOLE_SESSION) {
    if (cycle) run(direction === 1 ? "agent.next" : "agent.prev");
  } else if (!state.busy && state.tabs?.length) {
    const index = cycle ? (state.tabs.findIndex(t => t.slot === state.slot) + direction + state.tabs.length) % state.tabs.length : Number(match[1]) - 1;
    const tab = state.tabs[index];
    if (tab && tab.slot !== state.slot) present({ ...state, slot: tab.slot }, mod);
  }
  return true;
}
export function renderConsole(mod) {
  const p = props(), t = theme(), state = shared(CONSOLE_STATE);
  const button = (id, label, action, disabled = false) => div().id(id).flex_none().px(8).h_full().flex().gap(4).items_center().rounded(6)
    .when(!disabled, b => b.cursor_pointer().hover(s => s.bg(t.hover)))
    .text_color(disabled ? t.dim : t.foreground)
    .on_mouse_down("left", (_e, cx) => cx.stop_propagation())
    .on_click((_e, cx) => { cx.stop_propagation(); if (!disabled) action(cx); }).child(label);
  if (p.consoleMenu) {
    return v_flex().size_full().p(6).gap(4).bg(t.background).children(CONSOLE_MACHINES.map(machine =>
      button(`console-add-${machine}`, machine, cx => {
        closeOverlay(p.overlay); // Dismiss menu before replacing the console.
        const current = shared(CONSOLE_STATE);
        if (current?.id !== p.consoleParent) return;
        cx.spawn(async () => { await changeConsole(mod, current, "add", machine); });
      }).h(32)));
  }
  const current = () => shared(CONSOLE_STATE)?.id === p.overlay && !shared(CONSOLE_STATE)?.busy ? shared(CONSOLE_STATE) : null;
  const bar = h_flex().size_full().p(6).gap(4).bg(t.background).text_color(t.foreground).border_b_1().border_color(t.border).text_size(12);
  const strip = h_flex().id("console-tab-scroll").flex_1().min_w(0).h_full().gap(4).overflow_x_scrollbar();
  const tabs = state?.tabs ?? [], live = terminals();
  for (const [index, tab] of tabs.entries()) {
    const glyph = live.find(row => row.address.startsWith(`${tab.machine}/`) && row.meta?.["vega.host"])?.meta["vega.host"] ?? "▣";
    const multiple = tabs.filter(t => t.machine === tab.machine).length > 1;
    strip.child(button(`console-tab-${tab.slot}`, `${glyph} ${tab.machine}${multiple ? ` ${tab.number}` : ""}`, () => {
      const s = current();
      if (s) present({ ...s, slot: tab.slot }, mod);
    }).when(tab.slot === state?.slot, b => b.bg(t.raised).border_b_2().border_color(t.accent))
      .when(index < 9, b => b.child(div().text_size(10).text_color(t.dim).child(`⌘⌥${index + 1}`)))
      .child(button(`console-end-${tab.slot}`, "×", cx => {
        const s = current();
        if (s) cx.spawn(async () => { await changeConsole(mod, s, "close", tab.machine, tab.slot); });
      }, tabs.length <= 1).tooltip(tabs.length <= 1 ? "Keep at least one shell" : "End shell")));
  }
  strip.child(button("console-add", "+", () => {
    const s = current();
    if (!s || s.menuId) return;
    const menuId = openOverlay({ mod, kind: "popup", width: 200, height: 180, props: { consoleMachine: p.consoleMachine, consoleMenu: true, consoleParent: p.overlay } });
    setShared(CONSOLE_STATE, { ...s, menuId });
  }).tooltip("Add machine shell"));
  bar.child(strip);
  const step = sizeIndex();
  for (const delta of [-1, 1]) {
    const next = CONSOLE_SIZES[step + delta];
    bar.child(button(delta < 0 ? "console-shrink" : "console-grow", svg(delta < 0 ? "mods/pane/unzoom.svg" : "mods/pane/zoom.svg").size(14), () => {
      const s = current();
      if (!s || !next) return;
      setShared("vega.console.size", next.label);
      try { localStorage.setItem("console-size", next.label); } catch (_) {}
      present(s, mod);
    }, !next).tooltip(next ? `${delta < 0 ? "Smaller" : "Larger"}: ${next.label}` : `Already ${CONSOLE_SIZES[step].label}`));
  }
  return bar.child(button("console-close", "×", () => {
    const s = current();
    if (!s) return;
    setShared(CONSOLE_STATE, null);
    if (s.menuId) closeOverlay(s.menuId);
    closeOverlay(p.overlay);
  }).tooltip("Close console (Cmd-K); Esc goes to the shell"));
}
