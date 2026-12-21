//! Mux owns terminal creation and input; vega retains launch policy and lineage.
use super::*;
use vega_herdr::builder;
use vega_herdr::mux::{self, Exec, ExecOutput, Spawn, State};
use vega_herdr::state::SpawnRecord;
use vega_herdr::ui;

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    name: &str,
    kind: &str,
    cwd: Option<String>,
    place: Place,
    prompt: Option<&str>,
    user: &[String],
    no_parent: bool,
    mode: Mode,
    extra: &[String],
    tier: Option<&str>,
    policy: Option<&tier::Policy>,
    old: Option<&SpawnRecord>,
) -> Result<String, Failure> {
    let mux = mux::current()?;
    let guard_dir = if machine().is_some() {
        env::current_dir().unwrap_or_default()
    } else {
        cwd.as_ref()
            .map(PathBuf::from)
            .unwrap_or_else(|| env::current_dir().unwrap_or_default())
    };
    let guard = old
        .and_then(|r| r.steering.clone())
        .map(|g| Ok(Some(g)))
        .unwrap_or_else(|| {
            vega_herdr::steering::guard::context(
                &guard_dir,
                policy
                    .and_then(|p| p.bead.as_deref())
                    .or_else(|| old.and_then(|r| r.bead.as_deref())),
                policy.and_then(|p| p.dispatch.as_deref()),
            )
        });
    let guard = guard?;
    if guard.as_ref().is_some_and(|g| g.dispatch.is_some())
        && (no_parent
            || mode != Mode::Headless
            || !extra.is_empty()
            || !["codex", "claude", "pi", "agy"].contains(&kind))
    {
        return Err(Failure::new(
            "dispatch_policy",
            "automatic dispatch requires parent tracking, headless mode and the pinned tier model",
            "use the reserved tier without a model override or --no-parent/--headed",
        ));
    }
    if let Some(guard) = &guard {
        vega_herdr::steering::guard::check(
            guard,
            "check_launch",
            serde_json::json!({"tier":tier}),
        )?;
    }
    if !valid_agent_name(name) {
        return Err(Failure::new(
            "invalid_agent_name",
            "invalid agent name",
            "use [a-z][a-z0-9-], at most 24 characters",
        ));
    }
    if machine().is_some() && cwd.is_none() {
        return Err(Failure::new(
            "usage",
            "--cwd is required with --machine",
            "pass an absolute directory on that machine",
        ));
    }
    if matches!(place, Place::At(At::Split | At::Workspace)) && old.is_none() {
        return Err(Failure::new(
            "usage",
            "hc spawns open a tab in the caller's space",
            "use --at tab, or --worktree <branch>",
        ));
    }
    let local_builder = builder::local(false)?;
    let mut builder_route = local_builder.then_some(builder::Route::Local);
    if let Some(m) = machine() {
        if local_builder {
            return Err(builder::denied());
        }
        vega_herdr::hc::check_direction(m)?;
        vega_herdr::paused::check(m)?;
        let list = mux.machines()?;
        builder_route = builder::route(m, &list)?;
        if !list.iter().any(|saved| saved.name == m) {
            let here = vega_herdr::state::post_host();
            return Err(Failure::new(
                "unknown_machine",
                format!("caller on {here} has no saved --machine label {}", cell(m)),
                &format!("check `hc machine ls` on {here} and use the exact saved label"),
            ));
        }
    }
    let builder_host = builder_route.is_some();
    let mut cwd =
        cwd.unwrap_or_else(|| env::current_dir().unwrap_or_default().display().to_string());
    if machine().is_none() {
        cwd = expand_home(&cwd, &env::var("HOME").unwrap_or_default());
    }
    if builder_host {
        builder::launch(kind, user, extra)?;
        builder::preflight(mux, machine(), &cwd, true)?;
    }
    match backend::info(name) {
        Ok(v) if v.state == State::Live => {
            return Err(Failure::new(
                "name_taken",
                format!("{name} is already running"),
                "choose another name or send to the running agent",
            ))
        }
        Ok(_) => (),
        Err(f) if f.code == "pane_not_found" => (),
        Err(f) => return Err(f),
    }
    let own = mux.own().ok().flatten();
    let selection = tier::select(kind, tier, extra, Some(&cwd), policy.map(|p| p.effort))?;
    if builder_host {
        builder::launch(kind, user, &selection.args)?;
    }
    if let Some(policy) = policy {
        policy.record(&selection, Some(&cwd))?;
    }
    let remote_prepared = if let Some(target) = machine() {
        let prepared = prepare_remote(target, kind, &cwd, &place)?;
        if matches!(place, Place::Worktree { .. }) {
            cwd = prepared["cwd"]
                .as_str()
                .filter(|s| Path::new(s).is_absolute())
                .ok_or_else(|| {
                    Failure::new(
                        "remote_prepare_failed",
                        "target returned no worktree path",
                        "deploy matching vega binaries to the target",
                    )
                })?
                .into();
        }
        Some(prepared)
    } else {
        None
    };
    let placement = match &place {
        Place::Worktree { branch, base } => {
            let (path, how) = if let Some(prepared) = &remote_prepared {
                (
                    cwd.clone(),
                    prepared["how"]
                        .as_str()
                        .unwrap_or("prepared remotely")
                        .to_string(),
                )
            } else {
                worktree::hc_worktree(&cwd, branch, base.as_deref())?
            };
            cwd = path;
            println!("worktree: {} ({how})", cell(branch));
            ui::Place::NewSpace {
                name: branch.clone(),
            }
        }
        _ => ui::Place::Tab,
    };

    if machine().is_none() && !no_parent {
        vega_herdr::project::resolve_optional(Path::new(&cwd), &vega_herdr::state::post_host())?;
    }
    let executable = remote_prepared
        .as_ref()
        .filter(|v| v["platform"] == "windows")
        .and_then(|v| v["executable"].as_str())
        .unwrap_or(kind)
        .to_string();
    let launcher = (machine().is_none() && !builder_host)
        .then(vega_herdr::launch::toolbox_launcher)
        .flatten();
    let (trust_line, direnv) = if let Some(prepared) = remote_prepared {
        (
            prepared["trust"].as_str().map(String::from),
            prepared["direnv_allowed"].as_bool().filter(|_| {
                prepared["platform"] != "windows" && matches!(kind, "codex" | "pi" | "agy")
            }),
        )
    } else if builder_host {
        (trust::apply(kind, &cwd), None)
    } else {
        (
            trust::apply(kind, &cwd),
            trust::direnv_allowed(kind, &cwd, launcher.as_deref()),
        )
    };
    if let Some(line) = trust_line {
        println!("{line}");
    }
    let actor = beads_actor(&cwd);
    let caller_socket = env::var("SSH_AUTH_SOCK").ok();
    let socket = spawn_socket(machine(), caller_socket.as_deref());
    let vars = spawn_env(kind, actor.as_deref(), socket, user);
    let mut labels = serde_json::json!({
        "vega.kind":kind, "vega.harness":kind, "vega.mode":mode.as_str(), "vega.role":"sentinel"
    });
    if let Some(tier) = tier {
        labels["vega.tier"] = tier.into();
    }
    if let Some(model) = &selection.model {
        labels["vega.model"] = model.clone().into();
    }
    if let Some(effort) = selection
        .effort
        .as_deref()
        .or_else(|| old.and_then(|r| r.effort.as_deref()))
    {
        labels["vega.effort"] = effort.into();
    }
    if let Some(why) = policy
        .and_then(|p| p.why.as_deref())
        .or_else(|| old.and_then(|r| r.tier_why.as_deref()))
    {
        labels["vega.tier-why"] = why.into();
    }
    if let Some(bead) = policy
        .and_then(|p| p.bead.as_deref())
        .or_else(|| old.and_then(|r| r.bead.as_deref()))
    {
        labels["vega.bead"] = bead.into();
    }
    if let Some(g) = &guard {
        labels["vega.project"] = g.project.clone().into();
        labels["vega.owner"] = g.owner.clone().into();
        if let Some(id) = &g.dispatch {
            labels["vega.dispatch"] = id.clone().into();
        }
    }
    let mut launch_env = serde_json::Map::new();
    for k in ["TERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "COLORTERM"] {
        if let Ok(v) = env::var(k) {
            launch_env.insert(k.into(), v.into());
        }
    }
    for var in vars {
        if let Some((k, v)) = var.split_once('=') {
            launch_env.insert(k.into(), v.into());
        }
    }
    let mut args = vec![executable];
    let mut agent_args = spawn_args(kind, &[("SSH_AUTH_SOCK", socket)], user, &[]);
    if kind == "codex" {
        // The child ID/socket are created by hc, not the parent's environment.
        agent_args.extend([
            "-c".into(),
            "shell_environment_policy.inherit=\"all\"".into(),
        ]);
    }
    agent_args.extend(selection.args.clone());
    args.extend(agent_args);
    // An in-place resume after a reboot repeats this launch (resume.rs).
    let launch_argv = args.clone();
    // Only what vega set: explicit --env values are never stored (reopen.md).
    let resume_env: Vec<String> = launch_env
        .iter()
        .filter(|(k, _)| !k.starts_with("TERM") && *k != "COLORTERM")
        .filter_map(|(k, v)| v.as_str().map(|v| format!("{k}={v}")))
        .filter(|kv| !user.contains(kv))
        .collect();
    if let Some(p) = prompt {
        if builder_host {
            // A brief starting with '-' must never become a Codex option.
            args.push("--".into());
        }
        args.extend(prompt_flag(kind).map(String::from));
        args.push(if no_parent && own.is_none() {
            p.into()
        } else {
            backend::body(p, handoff(no_parent, mode).0, machine().is_some())?
        });
    }
    if let Some(w) = visible_env_warning(user, launcher.is_some()) {
        eprintln!("{w}");
    }
    if !builder_host {
        trust::apply_direnv(&mut args, direnv);
    }
    let args = match &launcher {
        Some(l) => vega_herdr::launch::toolbox_argv(
            l,
            launch_env
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|v| (k.as_str(), v))),
            args,
        ),
        None => args,
    };
    let mut spec = Spawn {
        builder_route,
        argv: args,
        env: launch_env
            .iter()
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect(),
        meta: serde_json::from_value(labels).expect("string metadata"),
        cwd: Some(cwd.clone()),
        name: Some(name.into()),
        machine: machine().map(String::from),
        parent: own.clone().filter(|_| !no_parent),
        outlive_parent: true,
        ..Default::default()
    };
    let mut ui_api = ui::api::connect();
    // Remote UI placement previously set this before spawn. Keep the terminal
    // across connection loss while its layout is assigned after spawn.
    if ui_api.is_some() && spec.machine.is_some() && mux.caps().shell_recovery {
        spec.keep = true;
    }
    let ui = ui_api.is_none().then(|| ui::detect(machine()));
    let placed = match &ui {
        Some(ui) => ui.place(&mut spec, &placement, mux)?,
        None => ui::Placed::Unplaced,
    };
    // Recheck after worktree/model/UI preparation and immediately before launch.
    let launch = match &guard {
        Some(g) => Some(vega_herdr::steering::guard::check(
            g,
            "launch",
            serde_json::json!({"tier":tier,"name":name,"machine":machine().unwrap_or(vega_herdr::state::post_host().as_str()),"branch":match &place {Place::Worktree{branch,..}=>Some(branch.as_str()),_=>None}}),
        )?),
        None => None,
    };
    let v = match mux.spawn(&spec) {
        Ok(v) => v,
        Err(e) => {
            placed.cancel(mux);
            if let Some(g) = guard.as_ref().filter(|g| g.dispatch.is_some()) {
                let _ = vega_herdr::steering::guard::check(
                    g,
                    "failed",
                    serde_json::json!({"result":e.message}),
                );
            }
            return Err(e);
        }
    };
    // Avoid a nice wrapper. direnv exec replaces itself with the harness,
    // preserving its PID. The labels also carry the harness identity.
    // With the toolbox launcher `pid` is the `toolbox` client on the host, not the agent (that
    // runs in the container), so renicing it would not slow the agent: skip it.
    if renice_pid(machine().is_some(), launcher.is_some()) {
        if let Some(pid) = v.pid.filter(|p| *p > 1) {
            let _ = Command::new("renice")
                .args([AGENT_NICE, "-p", &pid.to_string()])
                .output();
        }
    }
    let pane = v.id.record_address();
    if let Some(api) = &mut ui_api {
        api.place(&v.id, &placement, own.as_ref());
    } else if let Some(ui) = &ui {
        ui.placed(&v, &placed)?;
    }
    let mut record = old.cloned().unwrap_or_else(|| SpawnRecord {
        backend: mux.backend().to_string(),
        pane: pane.clone(),
        name: name.into(),
        kind: kind.into(),
        cwd: reopen::recorded_cwd(&cwd),
        parent: own
            .as_ref()
            .filter(|_| !no_parent)
            .map(|o| vega_herdr::state::Parent {
                pane: o.record_address(),
                host: vega_herdr::state::post_host(),
            }),
        mode: mode.as_str().into(),
        task: prompt.and_then(task_label),
        session: None,
        extra: selection.args.clone(),
        tier: tier.map(String::from),
        model: selection.model.clone(),
        effort: selection.effort.clone(),
        tier_why: policy.and_then(|p| p.why.clone()),
        bead: policy.and_then(|p| p.bead.clone()),
        steering: guard.clone(),
        ..Default::default()
    });
    record.pane = if v.id.backend == mux::Backend::Rex {
        v.id.on_owner(&vega_herdr::state::post_host()).to_string()
    } else {
        pane.clone()
    };
    record.argv = launch_argv;
    record.env = resume_env;
    record.started_ms = Some(vega_herdr::notes::now_ms());
    let saved = reopen::save_best_effort(&record);
    if let Some(old) = old.filter(|o| saved && o.pane != pane) {
        if let Some(p) = state_file("spawns", &old.pane) {
            let _ = std::fs::remove_file(p);
        }
    }
    save_mode(machine(), &pane, name, mode);
    vega_herdr::state::restore_parent(&pane, name, record.parent.as_ref());
    save_task(&pane, record.task.as_deref());
    if let Some(parent) = own.filter(|_| !no_parent && old.is_none() && machine().is_none()) {
        lanes::record_if_uac(
            Path::new(&cwd),
            &env::current_dir().unwrap_or_default(),
            &parent.record_address(),
        )?;
    }
    vega_herdr::history::emit(
        "spawn",
        serde_json::json!({"pane":pane,"backend":mux.backend().to_string(),"kind":kind,"parent":record.parent,"tier":record.tier,"model":record.model,"cwd":cwd,"brief":prompt,"started":true}),
    );
    let undelivered = prompt.filter(|_| {
        v.first_message_sent == Some(false)
            || (!mux.caps().first_turn_wait && v.first_message_sent.is_none())
    });
    let mut brief_retained = undelivered.is_some_and(|text| {
        keep_brief(
            &pane,
            &KeptBrief {
                name: name.into(),
                kind: kind.into(),
                cwd: cwd.clone(),
                brief: text.into(),
                no_parent,
            },
        )
    });
    if let Some(host) = machine() {
        remote_spawn::save(host, &record, undelivered)?;
        brief_retained |= undelivered.is_some();
    }
    if let Some(g) = guard.as_ref().filter(|g| g.dispatch.is_some()) {
        if !saved {
            return Err(Failure::new(
                "dispatch_receipt",
                "terminal started but its SpawnRecord was not saved; slot retained",
                "inspect pane, mail and branch; never start a replacement",
            ));
        }
        vega_herdr::steering::guard::check(
            g,
            "receipt",
            serde_json::json!({"pane":pane,"nonce":launch.as_ref().and_then(|v|v["dispatch"]["nonce"].as_str())}),
        )?;
    }
    let recovery = || {
        if brief_retained {
            format!("use `vega mux spawn --resume {pane}`")
        } else {
            "send the original brief manually if still needed (the brief could not be saved)"
                .to_string()
        }
    };
    if let Some(dialog) = startup_dialog(mux, &v, kind) {
        let hint = if undelivered.is_some() {
            format!(
                "inspect `vega mux dialog {pane}` and resolve startup, then {}",
                recovery()
            )
        } else {
            format!("inspect `vega mux dialog {pane}` and resolve startup in the terminal")
        };
        return Err(Failure::new(
            "startup_dialog",
            format!(
                "terminal {pane} is waiting at a {} dialog: {}",
                dialog.kind.as_str(),
                dialog.title
            ),
            &hint,
        ));
    }
    if prompt.is_some() && v.first_message_sent == Some(false) {
        return Err(Failure::new(
            "brief_not_delivered",
            format!("terminal {pane} started, but hc did not deliver its first message"),
            &format!(
                "inspect `vega mux show {pane}` and resolve startup, then {}",
                recovery()
            ),
        ));
    }
    println!(
        "spawned: {name} ({kind})\npane: {pane}\nbackend: {}\ncwd: {}",
        mux.backend(),
        cell(&cwd)
    );
    if prompt.is_some() {
        println!("prompt: passed to harness at launch; use show to inspect startup");
        if v.first_message_sent.is_none() && brief_retained {
            println!("delivery: consumption unknown; brief retained; inspect startup before any explicit send");
        }
    }
    let ledger = vega_herdr::resets::read().unwrap_or_default();
    // Route facts for the spawned model.
    let route = selection.model.as_deref().and_then(|m| {
        let resolved = vega_lanista::routes::resolve_facts(m, vega_lanista::seats::DEFAULT_SEAT);
        resolved.report();
        resolved.facts
    });
    let (field, warning) = capacity::spawn_check(
        kind,
        &selection.args,
        capacity::read(),
        &ledger,
        capacity::now(),
        route.as_ref(),
    );
    println!("{field}");
    if let Some(w) = warning {
        eprintln!("{w}");
    }
    Ok(pane)
}

/// Classifying a screen is policy; reading it belongs to the selected mux.
fn startup_dialog(
    mux: &dyn mux::Mux,
    terminal: &mux::Terminal,
    kind: &str,
) -> Option<vega_herdr::dialog::Dialog> {
    let status = terminal
        .agent
        .as_ref()
        .map_or("unknown", |a| a.status.as_str());
    let status = if terminal.first_message_sent == Some(false) {
        "unknown"
    } else {
        status
    };
    if !matches!(status, "blocked" | "unknown") {
        return None;
    }
    let screen = mux.read(&terminal.id, mux::Lines::Visible).ok()?;
    vega_herdr::dialog::classify(&screen, kind, status)
}

/// Prepare on the target: filesystem paths and worktrunk hooks belong there.
fn prepare_remote(target: &str, kind: &str, cwd: &str, place: &Place) -> Result<Value, Failure> {
    let mut args = vec!["vega-mux", "prepare", "--kind", kind, "--cwd", cwd];
    if target == builder::HOST {
        args.push("--require-builder");
    }
    if let Place::Worktree { branch, base } = place {
        args.extend(["--worktree", branch]);
        if let Some(base) = base {
            args.extend(["--base", base]);
        }
    }
    let wrapped = mux::current()?
        .exec(
            Some(target),
            &Exec {
                argv: args.into_iter().map(String::from).collect(),
                // Keep the existing checkout budget on top of the setup wait.
                timeout: std::time::Duration::from_secs(120)
                    + if matches!(place, Place::Worktree { .. }) {
                        worktree::SETUP_TIMEOUT
                    } else {
                        std::time::Duration::ZERO
                    },
                ..Default::default()
            },
        )
        .map_err(|f| {
            Failure::new(
                "remote_prepare_failed",
                format!("cannot prepare {target}: {}", f.message),
                "deploy matching vega binaries to the target and check its cwd and hc connection",
            )
        })?;
    let prepared = exec_output(target, &wrapped)?;
    if target == builder::HOST {
        if wrapped.signal.is_some()
            || wrapped.truncated
            || wrapped.timed_out
            || prepared["builder_uid"] != builder::UID
            || prepared["platform"] == "windows"
            || (!matches!(place, Place::Worktree { .. }) && prepared["cwd"] != cwd)
        {
            return Err(builder::denied());
        }
        builder::path(prepared["cwd"].as_str().ok_or_else(builder::denied)?)?;
    }
    if prepared["schema"] != 1
        || !prepared
            .get("trust")
            .is_some_and(|v| v.is_null() || v.is_string())
    {
        return Err(Failure::new(
            "remote_prepare_failed",
            "target returned an incompatible preparation result",
            "deploy the matching vega version to the target before spawning",
        ));
    }
    if prepared["platform"] == "windows" {
        if matches!(place, Place::Worktree { .. }) {
            return Err(Failure::new(
                "unsupported",
                "Windows targets do not support --worktree",
                "create the checkout separately and spawn with --cwd <absolute Windows path>",
            ));
        }
        let executable = prepared["executable"].as_str().unwrap_or("");
        if !matches!(kind, "codex" | "claude")
            || !windows_absolute(executable)
            || !executable.to_ascii_lowercase().ends_with(".exe")
            || !windows_absolute(cwd)
            || prepared["cwd"] != cwd
        {
            return Err(Failure::new(
                "remote_prepare_failed",
                "target returned an invalid Windows preparation result",
                "deploy matching vega binaries and pass an absolute Windows checkout path",
            ));
        }
    }
    Ok(prepared)
}

// Validate target paths using Windows syntax, independent of the coordinator OS.
fn windows_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || path.strip_prefix("\\\\").is_some_and(|p| {
            let mut parts = p.split('\\');
            parts.next().is_some_and(|s| !s.is_empty())
                && parts.next().is_some_and(|s| !s.is_empty())
        })
}

/// The launcher forwards the spawn env as `env K=V` argv words, so `--env` values show in `ps`
/// and `/proc/<pid>/cmdline`. One warning naming the keys (never the values) when that applies.
fn visible_env_warning(user: &[String], wrapped: bool) -> Option<String> {
    let keys: Vec<&str> = user
        .iter()
        .filter_map(|v| v.split_once('=').map(|(k, _)| k))
        .collect();
    (wrapped && !keys.is_empty()).then(|| {
        format!(
            "warning: --env values are visible in the process list (the toolbox launcher passes them as argv): {}",
            keys.join(", ")
        )
    })
}

/// Whether `terminal.run`'s `pid` is the agent: a local spawn the launcher did not wrap.
fn renice_pid(remote: bool, wrapped: bool) -> bool {
    !remote && !wrapped
}

/// `machine.exec` wraps the program's output: base64 `stdout`, its exit `code`.
fn exec_output(target: &str, wrapped: &ExecOutput) -> Result<Value, Failure> {
    let fail = |m: String| {
        Failure::new(
            "remote_prepare_failed",
            m,
            "deploy the matching vega version to the target before spawning",
        )
    };
    let stdout = &wrapped.stdout;
    if wrapped.code != Some(0) {
        return Err(fail(format!(
            "{target}: vega-mux prepare exited {}: {}",
            wrapped
                .code
                .map_or_else(|| "null".into(), |c| c.to_string()),
            serde_json::from_slice::<Value>(stdout)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from))
                .unwrap_or_else(|| String::from_utf8_lossy(&wrapped.stderr).trim().to_string())
        )));
    }
    serde_json::from_slice(stdout)
        .map_err(|e| fail(format!("{target}: prepare output is not JSON: {e}")))
}

pub fn reopen(r: &SpawnRecord, extra: &[String]) -> Result<(), Failure> {
    if let Some(g) = &r.steering {
        vega_herdr::steering::guard::check(g, "resume", serde_json::json!({}))?;
        if g.dispatch.is_some() {
            return Err(Failure::new(
                "dispatch_reopen",
                "a closed dispatch terminal needs UAC receipt reconciliation",
                "retain the dispatch slot; do not infer a replacement from a missing pane",
            ));
        }
    }
    for target in [&r.name, &r.pane] {
        match backend::info(target) {
            Ok(v) if v.state == State::Live => {
                return Err(Failure::new(
                    "agent_running",
                    "original terminal or name is still live",
                    "close it before reopening",
                ))
            }
            Ok(_) => (),
            Err(f) if f.code == "pane_not_found" => (),
            Err(f) => return Err(f),
        }
    }
    reopen::save(r)?;
    reopen::receipt::ensure_cwd(r)?;
    spawn(
        &r.name,
        &r.kind,
        Some(r.cwd.clone()),
        Place::At(At::Tab),
        None,
        &[],
        r.parent.is_none(),
        Mode::parse(&r.mode).unwrap_or(Mode::Headed),
        extra,
        r.tier.as_deref(),
        None,
        Some(r),
    )
    .map(|_| ())
}
pub fn resume(pane: &str) -> Result<(), Failure> {
    let r = kept_brief(pane).ok_or_else(|| {
        Failure::new(
            "no_brief",
            "no undelivered brief saved",
            "inspect `vega mux show` before sending another prompt",
        )
    })?;
    let address = backend::address(pane)?;
    let id = mux::TerminalId::parse(&address);
    let owner = id
        .as_ref()
        .and_then(|id| id.machine.as_deref())
        .or(machine());
    let api = mux::current()?;
    let builder_host = builder::endpoint(api, owner)?.is_some();
    if builder_host {
        builder::launch(&r.kind, &[], &[])?;
        builder::preflight(api, owner, &r.cwd, false)?;
    }
    let a = backend::agent(pane)?;
    let agent = &a["result"]["agent"];
    if !same_agent(&r, agent)
        || (builder_host && (str_of(agent, "cwd") != r.cwd || str_of(agent, "agent") != r.kind))
    {
        return Err(Failure::new(
            "pane_reused",
            "terminal no longer matches the saved brief",
            "spawn a new agent",
        ));
    }
    let saved = vega_herdr::state::spawn_records()
        .into_iter()
        .find(|saved| saved.pane == address);
    if let Some(g) = saved.as_ref().and_then(|r| r.steering.as_ref()) {
        vega_herdr::steering::guard::check(g, "resume", serde_json::json!({}))?;
    } else if api.resolve(pane, owner)?.meta.contains_key("vega.dispatch") {
        return Err(Failure::new(
            "dispatch_receipt_missing",
            "dispatch launch record is missing",
            "retain its slot and inspect the pane, mail and branch with the UAC",
        ));
    }
    backend::send(
        pane,
        &r.brief,
        handoff(r.no_parent, mode_of(owner, &address, &r.name)).0,
    )?;
    drop_kept_brief(pane);
    println!("prompt: sent");
    Ok(())
}

/// Socket paths belong to their host. Remote spawns use the target's login
/// environment unless the caller explicitly supplies a target path via --env.
fn spawn_socket<'a>(target: Option<&str>, caller: Option<&'a str>) -> Option<&'a str> {
    caller.filter(|_| target.is_none())
}

/// The flag before the launch prompt. agy (1.5.32) rejects a positional
/// prompt and reads it only from -p, -i or stdin; -i keeps the session
/// interactive. The other kinds take the prompt as the last argument.
fn prompt_flag(kind: &str) -> Option<&'static str> {
    (kind == "agy").then_some("-i")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_spawn_does_not_forward_host_local_socket() {
        let caller = Some("/tmp/caller-agent.sock");
        assert_eq!(spawn_socket(None, caller), caller);
        assert_eq!(spawn_socket(None, None), None);
        for kind in ["codex", "claude", "pi", "agy"] {
            let socket = spawn_socket(Some("target"), caller);
            let vars = spawn_env(kind, None, socket, &[]);
            assert!(!vars.iter().any(|v| v.starts_with("SSH_AUTH_SOCK=")));
            let args = spawn_args(kind, &[("SSH_AUTH_SOCK", socket)], &[], &[]);
            assert!(!args.iter().any(|v| v.contains("SSH_AUTH_SOCK")));
            for value in ["/tmp/target-agent.sock", ""] {
                let user = [format!("SSH_AUTH_SOCK={value}")];
                let vars = spawn_env(kind, None, socket, &user);
                assert!(vars.contains(&user[0]));
                let args = spawn_args(kind, &[("SSH_AUTH_SOCK", socket)], &user, &[]);
                assert!(!args.iter().any(|v| v.contains("/tmp/caller-agent.sock")));
                if kind == "codex" {
                    assert!(args.iter().any(|v| v
                        == &format!(
                            "shell_environment_policy.set.SSH_AUTH_SOCK={}",
                            serde_json::to_string(value).unwrap()
                        )));
                }
            }
        }
    }

    #[test]
    fn agy_gets_its_prompt_through_the_interactive_flag() {
        assert_eq!(prompt_flag("agy"), Some("-i"));
        for kind in ["claude", "codex", "pi"] {
            assert_eq!(prompt_flag(kind), None, "{kind}");
        }
    }

    #[test]
    fn env_warning_names_keys_not_values_and_only_with_the_launcher() {
        let user = ["TOKEN=s3cret".to_string(), "EMPTY=".to_string()];
        let w = visible_env_warning(&user, true).unwrap();
        assert!(w.contains("TOKEN, EMPTY"), "{w}");
        assert!(!w.contains("s3cret"));
        assert_eq!(visible_env_warning(&user, false), None);
        assert_eq!(visible_env_warning(&[], true), None);
    }

    #[test]
    fn renice_skips_remote_and_launcher_wrapped_spawns() {
        assert!(renice_pid(false, false));
        assert!(!renice_pid(false, true));
        assert!(!renice_pid(true, false));
    }
}
