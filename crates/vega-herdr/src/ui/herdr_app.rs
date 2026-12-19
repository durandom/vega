//! herdr-app CLI adapter; diagnostic strings retain the existing mux contract.
use super::*;
use crate::hc;
use base64::Engine;
use serde_json::{json, Value};
use std::{env, path::Path, process::Command, time::Duration};

thread_local! {
    static DEADLINE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Bound app subprocesses for registry work without changing the legacy path.
pub fn within<T>(timeout: Duration, run: impl FnOnce() -> T) -> T {
    struct Reset(Option<std::time::Instant>);
    impl Drop for Reset {
        fn drop(&mut self) {
            DEADLINE.set(self.0);
        }
    }
    let _reset = Reset(DEADLINE.replace(Some(std::time::Instant::now() + timeout)));
    run()
}

/// The shared herdr-app layout document. UI adapters choose their existing
/// deadline without exposing the hc transport to plugin consumers.
pub fn document(timeout: Duration) -> Result<Value, Failure> {
    if !supported() {
        return Err(Failure::new(
            "ui_unavailable",
            "herdr-app requires hc terminals",
            "use a registered vegad UI or run headless",
        ));
    }
    hc::rpc("doc.get", json!({"name":"herdr-app"}), timeout)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HerdrApp {
    offline: bool,
}

impl HerdrApp {
    /// An absent window does not erase placement inherited from a verified caller.
    pub(super) fn offline_for_caller() -> Option<Self> {
        if !supported() {
            return None;
        }
        let mux = crate::mux::current().ok()?;
        let own = mux.own().ok()??;
        mux.get(&own).ok()?.meta.get("herdr.space")?;
        Some(Self { offline: true })
    }
}

#[derive(Debug)]
pub enum Placement {
    Tab,
    Space {
        placeholder: Option<String>,
        tab: Option<String>,
    },
    Remote(RemotePlacement),
}

/// The configured socket is checked before invoking a CLI with legacy text errors.
/// Unlike exists(), connecting also rejects stale socket files.
pub fn supported() -> bool {
    crate::mux::current().is_ok_and(|mux| mux.backend() == crate::mux::Backend::Hc)
}

pub fn reachable() -> bool {
    if !supported() {
        return false;
    }
    #[cfg(unix)]
    {
        if DEADLINE.get().is_some() {
            let Ok(socket) =
                socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None)
            else {
                return false;
            };
            let Ok(address) = socket2::SockAddr::unix(socket_path()) else {
                return false;
            };
            socket
                .connect_timeout(&address, Duration::from_millis(250))
                .is_ok()
        } else {
            std::os::unix::net::UnixStream::connect(socket_path()).is_ok()
        }
    }
    #[cfg(not(unix))]
    {
        false
    }
}

#[cfg(unix)]
fn socket_path() -> std::path::PathBuf {
    app_home().join("herdr-app.sock")
}

fn app_home() -> std::path::PathBuf {
    env::var_os("HERDR_APP_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            env::var_os("XDG_CONFIG_HOME")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| Path::new(&env::var("HOME").unwrap_or_default()).join(".config"))
                .join("herdr-app")
        })
}

fn local_shown_space() -> Result<Option<String>, Failure> {
    let home = app_home();
    if !home.join("herdr-app.sock").exists() {
        return Err(Failure::new(
            "app_unavailable",
            "no local app socket",
            "open herdr-app",
        ));
    }
    shown_space()
}

fn shown_space() -> Result<Option<String>, Failure> {
    let v = app(&["ls"])?;
    let spaces = v["spaces"].as_array().ok_or_else(|| {
        Failure::new(
            "app_bad_output",
            "herdr-app ls has no spaces list",
            "inspect herdr-app status",
        )
    })?;
    Ok(spaces
        .iter()
        .find(|s| s["active"] == true)
        .and_then(|s| s["id"].as_str())
        .map(String::from))
}

pub fn app(args: &[&str]) -> Result<Value, Failure> {
    let mut command = Command::new("herdr-app");
    command.args(args);
    let output = if let Some(deadline) = DEADLINE.get() {
        crate::output_within(
            &mut command,
            deadline.saturating_duration_since(std::time::Instant::now()),
        )
    } else {
        command.output().map(Some)
    };
    let out = output.map_err(|e| {
        Failure::new(
            if e.kind() == std::io::ErrorKind::NotFound {
                "app_unavailable"
            } else {
                "app_failed"
            },
            e.to_string(),
            "open herdr-app",
        )
    })?;
    let out = out.ok_or_else(|| {
        Failure::new(
            "ui_unavailable",
            "herdr-app timed out",
            "check the app before retrying",
        )
    })?;
    // Older app CLIs have no structured transport error. Restrict the legacy
    // compatibility check to the explicit no-window diagnostic on failed calls.
    if !out.status.success()
        && [&out.stdout, &out.stderr].iter().any(|s| {
            String::from_utf8_lossy(s)
                .trim()
                .starts_with("no Herdr window at ")
        })
    {
        return Err(Failure::new(
            "app_unavailable",
            "no local app window",
            "open herdr-app",
        ));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| {
        Failure::new(
            "app_bad_output",
            "herdr-app returned non-JSON output",
            "inspect herdr-app status",
        )
    })?;
    if matches!(
        v["error"]["code"].as_str(),
        Some("no_window" | "app_unavailable")
    ) {
        return Err(Failure::new(
            "app_unavailable",
            "no local app window",
            "open herdr-app",
        ));
    }
    if !out.status.success() || v.get("error").is_some() {
        return Err(Failure::new(
            "app_failed",
            "herdr-app command failed",
            "inspect herdr-app status",
        ));
    }
    Ok(v)
}
#[derive(Debug)]
pub struct RemotePlacement {
    pub space: String,
    pub tab: String,
    pub(super) placeholder: Option<String>,
    window: Window,
}

#[derive(Debug)]
struct Window(Option<String>);
impl Window {
    fn call(&self, args: &[&str]) -> Result<Value, Failure> {
        let Some(host) = self.0.as_deref() else {
            return app(args);
        };
        let mut argv = vec!["herdr-app"];
        argv.extend(args);
        let timeout = Duration::from_secs(if args.first() == Some(&"do") { 30 } else { 3 });
        let timeout = DEADLINE
            .get()
            .map(|deadline| {
                deadline
                    .saturating_duration_since(std::time::Instant::now())
                    .min(timeout)
            })
            .unwrap_or(timeout);
        if timeout.is_zero() {
            return Err(unavailable());
        }
        let v = hc::rpc(
            "machine.exec",
            json!({"on":host,"argv":argv,"timeout":timeout.as_secs_f64()}),
            timeout.saturating_add(Duration::from_secs(1)),
        )?;
        if v["code"] != 0 || v["timed_out"] == true || v["truncated"] == true {
            return Err(unavailable());
        }
        let bytes = v["stdout"]
            .as_str()
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
            .ok_or_else(unavailable)?;
        let result: Value = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
        if result.get("error").is_some() {
            return Err(unavailable());
        }
        Ok(result)
    }
}
pub(super) fn unavailable() -> Failure {
    Failure::new(
        "app_unavailable",
        "no reachable herdr-app placement",
        "open herdr-app on a saved hc host connected to the target machine",
    )
}

/// Only accept IDs from the target's namespace; never borrow the parent's IDs.
fn local_id(id: &Value, machine: &str) -> Option<String> {
    let id = id.as_str()?;
    let id = id.strip_prefix(&format!("{machine}/")).unwrap_or(id);
    (!id.is_empty() && !id.contains('/')).then(|| id.to_owned())
}

/// Metadata reserved for agent policy, layout slots and existing panes.
pub fn reserved_layout(key: &str) -> bool {
    matches!(
        key,
        "vega.kind"
            | "vega.harness"
            | "vega.mode"
            | "vega.parent"
            | "vega.role"
            | "vega.window"
            | "vega.window.slot"
            | "herdr.space"
            | "herdr.tab"
    )
}

fn app_budget() -> Result<Duration, Failure> {
    let remaining = DEADLINE
        .get()
        .map(|deadline| deadline.saturating_duration_since(std::time::Instant::now()))
        .unwrap_or(Duration::from_secs(3));
    if remaining.is_zero() {
        return Err(unavailable());
    }
    Ok(remaining)
}

fn unplaced_program(mux: &dyn Mux, id: &TerminalId) -> Result<Terminal, Failure> {
    let t = mux.get_within(id, app_budget()?)?;
    if t.id != *id
        || t.state != crate::mux::State::Live
        || t.parent.is_some()
        || t.meta.keys().any(|k| reserved_layout(k))
    {
        return Err(Failure::new(
            "not_standalone",
            "requires a live, unplaced program without a parent",
            "inspect vega mux ls --json",
        ));
    }
    Ok(t)
}

/// A new program belongs in the owner's app, regardless of which machine
/// that app is currently showing. A space label lets it supply a fresh
/// tab and create the space if there is no local match.
pub fn owner_tab(id: &TerminalId) -> Result<Value, Failure> {
    let mux = crate::mux::current()?;
    if id.backend != crate::mux::Backend::Hc || mux.backend() != crate::mux::Backend::Hc {
        return Err(unavailable());
    }
    if let Some(host) = &id.machine {
        hc::check_direction(host)?;
        crate::paused::check(host)?;
    }
    unplaced_program(mux, id)?;
    let window = Window(id.machine.clone());
    let snapshot = window.call(&["ls"])?;
    let spaces = snapshot["spaces"].as_array().ok_or_else(unavailable)?;
    // The target's own app reports its local spaces and terminals without a
    // machine prefix. A remote space can show exactly the same folder.
    let local = |s: &&Value| s["machine"].as_str().unwrap_or("").is_empty();
    let contains = |tab: &Value| {
        tab["terminals"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["terminal"] == id.id)
    };
    // An app can already have an unlabelled pane in its layout.
    if spaces
        .iter()
        .filter(local)
        .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
        .any(contains)
    {
        return Err(Failure::new(
            "already_placed",
            "terminal already has a pane",
            "inspect the app on its host",
        ));
    }
    // The app query can take an entire remote round trip. A placement
    // made during it may have labels before it appears in the layout.
    let t = unplaced_program(mux, id)?;
    let space = spaces
        .iter()
        .filter(local)
        .find(|s| !t.cwd.is_empty() && s["folder"] == t.cwd)
        .and_then(|s| local_id(&s["id"], ""))
        .unwrap_or_else(|| {
            let base = format!("vega:sp:{}", id.id);
            let mut candidate = base.clone();
            for suffix in 1..=spaces.len() {
                if spaces.iter().all(|s| s["id"] != candidate) {
                    break;
                }
                candidate = format!("{base}:{suffix}");
            }
            candidate
        });
    mux.set_meta_within(id, &[("herdr.space", Some(&space))], app_budget()?)?;
    // Label adoption is asynchronous. A lost reply can follow an applied
    // change, so this loop only reads and never tries another window.
    for _ in 0..15 {
        let view = window.call(&["ls"])?;
        if let Some(tab) = view["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(local)
            .filter(|s| s["id"] == space)
            .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
            .find(|tab| contains(tab))
            .and_then(|tab| local_id(&tab["id"], ""))
        {
            return Ok(
                json!({"terminal":id.address(),"where":{"herdr.space":space,"herdr.tab":tab}}),
            );
        }
        std::thread::sleep(Duration::from_millis(100).min(app_budget()?));
    }
    Err(unavailable())
}

pub fn prepare(
    target: &str,
    cwd: &str,
    name: &str,
    mux: &dyn Mux,
) -> Result<RemotePlacement, Failure> {
    for window in windows(mux) {
        let Ok(snapshot) = window.call(&["ls"]) else {
            continue;
        };
        let Some(spaces) = snapshot["spaces"].as_array() else {
            continue;
        };
        // From the target's own window its spaces are local (machine:null).
        let app_target = if window.0.as_deref() == Some(target) {
            ""
        } else {
            target
        };
        let space = spaces
            .iter()
            .find(|s| s["machine"].as_str().unwrap_or("") == app_target && s["folder"] == cwd);
        let args = if let Some(space) = space {
            json!({"space":space["id"],"name":name,"folder":cwd,"focus":false})
        } else {
            json!({"machine":app_target,"name":name,"folder":cwd,"focus":false})
        };
        let command = if space.is_some() {
            "tab.new"
        } else {
            "space.new"
        };
        // Once a mutation has been attempted, do not retry on another screen:
        // a lost response could otherwise create duplicate spaces.
        let made = window.call(&["do", command, &args.to_string()])?;
        let namespace = if app_target.is_empty() { "" } else { target };
        let space_id = made.get("space").or_else(|| space.map(|s| &s["id"]));
        let space = space_id
            .and_then(|id| local_id(id, namespace))
            .ok_or_else(unavailable)?;
        let tab = local_id(&made["tab"], namespace).ok_or_else(unavailable)?;
        let placeholder = local_id(&made["terminal"], namespace)
            .filter(|id| crate::pane::is_hc_id(id))
            .map(|id| format!("{target}/{id}"));
        return Ok(RemotePlacement {
            space,
            tab,
            placeholder,
            window,
        });
    }
    Err(unavailable())
}

fn windows(mux: &dyn Mux) -> Vec<Window> {
    let mut endpoints = vec![Window(None)];
    if let Ok(machines) = mux.machines() {
        endpoints.extend(
            machines
                .into_iter()
                .filter(|m| crate::hc::check_direction(&m.name).is_ok())
                .map(|m| Window(Some(m.name))),
        );
    }
    endpoints
}

pub(super) fn remote_reachable(mux: &dyn Mux) -> bool {
    if !supported() {
        return false;
    }
    windows(mux)
        .into_iter()
        .any(|w| w.call(&["ls"]).is_ok_and(|v| v["spaces"].is_array()))
}

impl RemotePlacement {
    pub fn cleanup(&self, pane: &str, target: &str) {
        let Some(shell) = &self.placeholder else {
            return;
        };
        // Adoption is asynchronous. Closing the only pane before adoption can
        // destroy the space; leave the shell if the app cannot confirm it.
        for _ in 0..10 {
            let Ok(snapshot) = self.window.call(&["ls"]) else {
                break;
            };
            if snapshot["spaces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| local_id(&s["id"], target) == Some(self.space.clone()))
                .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
                .filter(|t| local_id(&t["id"], target) == Some(self.tab.clone()))
                .flat_map(|t| t["terminals"].as_array().into_iter().flatten())
                .any(|t| {
                    t["terminal"] == pane
                        || self.window.0.as_deref() == Some(target)
                            && t["terminal"].as_str() == pane.split('/').next_back()
                })
            {
                for verb in ["kill", "rm"] {
                    if let Err(f) = hc::hc_local(&[verb, shell]) {
                        eprintln!(
                            "warning: cannot {verb} placement shell {shell} ({})",
                            f.message
                        );
                        break;
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        eprintln!(
            "warning: placement shell {shell} retained; app has not confirmed adoption of {pane}"
        );
    }
}

/// Remote placement may use another saved host's app window.
pub(super) fn place_remote(spec: &mut Spawn, mux: &dyn Mux) -> Result<Placed, Failure> {
    let target = spec.machine.as_deref().expect("remote placement");
    match prepare(
        target,
        spec.cwd.as_deref().unwrap_or(""),
        spec.name.as_deref().unwrap_or(""),
        mux,
    ) {
        Ok(p) => {
            spec.meta.insert("herdr.space".into(), p.space.clone());
            spec.meta.insert("herdr.tab".into(), p.tab.clone());
            spec.keep = true;
            Ok(Placed::HerdrApp(Placement::Remote(p)))
        }
        Err(f) => {
            println!("placement: child remains unplaced ({}); open herdr-app on a saved hc host connected to {target} and retry placement there", crate::cell(&f.message));
            Ok(Placed::Unplaced)
        }
    }
}

impl Ui for HerdrApp {
    fn kind(&self) -> UiKind {
        UiKind::HerdrApp
    }
    fn place(&self, spec: &mut Spawn, place: &Place, mux: &dyn Mux) -> Result<Placed, Failure> {
        if matches!(place, Place::Background) {
            return Ok(Placed::Unplaced);
        }
        if spec.machine.is_some() {
            return place_remote(spec, mux);
        }
        self.place_for(spec, place, mux, mux.own().ok().flatten().as_ref())
    }
    fn placed(&self, t: &Terminal, placed: &Placed) -> Result<(), Failure> {
        match placed {
            Placed::HerdrApp(Placement::Remote(p)) => {
                p.cleanup(&t.id.address(), t.id.machine.as_deref().unwrap_or(""))
            }
            Placed::HerdrApp(Placement::Space {
                placeholder: Some(p),
                ..
            }) => {
                for verb in ["kill", "rm"] {
                    if let Err(f) = hc::hc_local(&[verb, p]) {
                        eprintln!(
                            "warning: cannot {verb} the space's placeholder shell {p} ({})",
                            f.message
                        );
                        break;
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn focus(&self, id: &TerminalId) -> Result<(), Failure> {
        if self.offline {
            return Err(Failure::new(
                "app_unavailable",
                "no local app socket",
                "open herdr-app",
            ));
        }
        app(&["do", "agent.focus", "--terminal", &id.address()]).map(|_| ())
    }
}

pub fn apply_spaces(agents: &mut [Value], doc: &Value) {
    for agent in agents {
        let space = agent["labels"]["herdr.space"].as_str();
        if let Some(s) = doc["value"]["spaces"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|s| space.is_some() && s["id"].as_str() == space)
        {
            agent["space_folder"] = s["folder"].clone();
            agent["space_name"] = s["name"].clone();
        }
    }
}

impl HerdrApp {
    fn place_for(
        &self,
        spec: &mut Spawn,
        place: &Place,
        mux: &dyn Mux,
        caller: Option<&TerminalId>,
    ) -> Result<Placed, Failure> {
        if matches!(place, Place::Background) {
            return Ok(Placed::Unplaced);
        }
        if spec.machine.is_some() {
            return place_remote(spec, mux);
        }
        if let Some(own) = caller.cloned() {
            if let Some(space) = mux.get(&own)?.meta.get("herdr.space") {
                spec.meta.insert("herdr.space".into(), space.clone());
            }
        }
        if self.offline {
            if matches!(place, Place::NewSpace { .. }) {
                println!("placement: no local herdr-app; started as a tab in the caller's space");
            }
            return Ok(Placed::Unplaced);
        }
        let Place::NewSpace { name } = place else {
            return Ok(Placed::HerdrApp(Placement::Tab));
        };
        let shown = local_shown_space();
        if shown.as_ref().is_err_and(|f| f.code == "app_unavailable") {
            println!("placement: no local herdr-app; started as a tab in the caller's space");
            return Ok(Placed::Unplaced);
        }
        if let Err(f) = &shown {
            eprintln!("warning: cannot read the shown herdr-app space ({}); the new space may take the screen", f.message);
        }
        let cwd = spec.cwd.as_deref().unwrap_or("");
        let v = app(&["do", "space.new", "--name", name, "--folder", cwd])?;
        let placeholder = v["terminal"].as_str().map(String::from);
        let space = v["space"].as_str().or(v["id"].as_str()).ok_or_else(|| {
            Failure::new(
                "app_bad_output",
                "new space has no id",
                "inspect herdr-app ls before retrying",
            )
        })?;
        spec.meta.insert("herdr.space".into(), space.into());
        if let Some(prev) = shown.ok().flatten().filter(|p| p != space) {
            if let Err(f) = app(&["do", "space.select", "--id", &prev]) {
                eprintln!(
                    "warning: cannot show space {prev} again ({}); the new space is shown",
                    f.message
                );
            }
        }
        Ok(Placed::HerdrApp(Placement::Space {
            placeholder,
            tab: v["tab"].as_str().map(String::from),
        }))
    }
}

/// Registry placement: the terminal exists before layout
/// work. The caller comes from the request, never from vegad's environment.
pub fn place_existing(
    id: &TerminalId,
    place: &Place,
    caller: Option<&TerminalId>,
) -> Result<Value, Failure> {
    let mux = crate::mux::current()?;
    let terminal = mux.get(id)?;
    let mut spec = Spawn {
        cwd: Some(terminal.cwd.clone()),
        name: Some(terminal.name.clone()),
        machine: id.machine.clone(),
        ..Default::default()
    };
    let ui = HerdrApp::default();
    let placed = ui.place_for(&mut spec, place, mux, caller)?;
    if matches!(placed, Placed::Unplaced) && !matches!(place, Place::Background) {
        return Err(unavailable());
    }
    if matches!(placed, Placed::HerdrApp(Placement::Tab)) && !spec.meta.contains_key("herdr.space")
    {
        let space = match terminal.meta.get("herdr.space") {
            Some(space) => Some(space.clone()),
            None => shown_space()?,
        };
        if let Some(space) = space {
            spec.meta.insert("herdr.space".into(), space);
        } else {
            return Err(unavailable());
        }
    }
    if let Placed::HerdrApp(Placement::Space { tab: Some(tab), .. }) = &placed {
        spec.meta.insert("herdr.tab".into(), tab.clone());
    }
    let changes: Vec<_> = spec
        .meta
        .iter()
        .map(|(k, v)| (k.as_str(), Some(v.as_str())))
        .collect();
    if !changes.is_empty() {
        mux.set_meta(id, &changes)?;
    }
    let mut confirmed = true;
    if matches!(
        &placed,
        Placed::HerdrApp(Placement::Space {
            placeholder: Some(_),
            ..
        })
    ) {
        confirmed = false;
        for _ in 0..10 {
            let Ok(snapshot) = app(&["ls"]) else { break };
            if snapshot["spaces"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|s| s["id"].as_str() == spec.meta.get("herdr.space").map(String::as_str))
                .flat_map(|s| s["tabs"].as_array().into_iter().flatten())
                .flat_map(|t| t["terminals"].as_array().into_iter().flatten())
                .any(|t| t["terminal"].as_str() == Some(id.address().as_str()))
            {
                confirmed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !confirmed {
            eprintln!("warning: placement shell retained; app has not confirmed adoption of {id}");
        }
    }
    if confirmed {
        ui.placed(&terminal, &placed)?;
    }
    Ok(json!({"terminal":id.address(),"where":spec.meta}))
}
