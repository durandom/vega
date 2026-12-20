use super::worker::LiveSources;
use super::*;

#[test]
fn scratch_cached_views_and_api() {
    let root = tempfile::tempdir().unwrap();
    let result = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "read_model::tests::scratch_views_fixture",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_STATE_HOME", root.path().join("state"))
        .env("HC_SESSION", "read-model-fixture")
        .env("VEGA_POST_HOST", "fixture")
        .env("VEGA_READ_FIXTURE", root.path())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn scratch_views_fixture() {
    let Some(root) = std::env::var_os("VEGA_READ_FIXTURE").map(PathBuf::from) else {
        return;
    };
    let root = root.join("state/vega");
    let now = now_ms();
    let write = |path: &str, data: Value| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, data.to_string()).unwrap();
    };
    write(
        "badges/v2/project.json",
        json!({"schema":2,"project":"org/project","at":now/1000,"decisions":1,"decision_texts":[{"id":"issue-1","question":"Choose?"}],"waiting_panes":[{"pane":"hc:t7"}]}),
    );
    write(
        "badges/remote/peer/project.json",
        json!({"schema":2,"project":"org/project","at":now/1000,"notes":1,"waiting_panes":[{"pane":"hc:t8"}]}),
    );
    write(
        "keychains.json",
        json!({"at":now/1000,"local":"fixture","rows":[{"host":"fixture","state":"unlocked","at":now/1000}]}),
    );
    let note = Note {
        host: "fixture".into(),
        project: Some("org/project".into()),
        title: "Review".into(),
        kind: "ask".into(),
        ..Default::default()
    };
    let store = Store {
        dir: root.join("notes"),
    };
    let note = store.add(note, now).unwrap();
    let mut reg = Registry {
        at_ms: now,
        ..Default::default()
    };
    let claim = json!({"schema":2,"host":"fixture","project":"org/project","pane":"hc:t7"});
    reg.entries
        .insert(vega_registry::uac_key("fixture", "org/project"), claim);
    let mut cache = Cache {
        machines: vec![json!({"name":"fixture","state":"connected"})],
        capacity: json!({"windows":[]}),
        ci: json!([]),
        sync: json!([{ "project":"org/project","state":"ok"}]),
        ..Default::default()
    };
    cache
        .sources
        .insert("capacity".into(), json!({"at_ms":now,"elapsed_ms":4}));
    cache.beads.insert("org/project".into(), json!({"open":2}));
    let first = cache.snapshot(&root, &reg);
    assert_eq!(first["attention"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(
        first["attention"]["rows"][1]["waiting_panes"][0]["pane"],
        "hc:peer/t8"
    );
    assert_eq!(
        first["machines"]["rows"][0]["keychain"]["state"],
        "unlocked"
    );
    assert_eq!(
        first["projects"]["org/project"]["asks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(first["projects"]["org/project"]["beads"]["open"], 2);
    assert_eq!(first["projects"]["org/project"]["uac"][0]["pane"], "hc:t7");
    // Heartbeats do not invalidate material state, but errors do.
    let second = cache.snapshot(&root, &reg);
    assert_eq!(first["rev"], second["rev"]);
    let shared = Shared::default();
    shared.publish(second.clone());
    let result = shared
        .get(
            "attention.get",
            &json!({"host":"peer","project":"org/project"}),
        )
        .unwrap();
    assert_eq!(result["rows"].as_array().unwrap().len(), 1);
    assert!(result["age_ms"].is_number());
    assert!(result["rows"][0]["age_ms"].is_number());
    assert!(result["sources"]["capacity"]["age_ms"].is_number());
    assert!(shared.get("project.overview", &json!({})).is_err());
    assert!(shared.get("attention.get", &json!({"host":1})).is_err());
    assert!(shared
        .get("project.overview", &json!({"project":"missing"}))
        .is_err());
    assert_eq!(
        shared
            .get("project.overview", &json!({"project":"org/project"}))
            .unwrap()["sync"][0]["state"],
        "ok"
    );
    assert_eq!(
        shared.get("notes.list", &json!({})).unwrap()["rows"][0]["unread"],
        true
    );
    mark(
        &root,
        &shared,
        "notes.read",
        &json!({"upto":{"fixture":note.id}}),
    )
    .unwrap();
    assert!(!store.seen().is_unread(&note));
    assert!(!store.seen().is_cleared(&note)); // unresolved asks cannot be hidden
    assert!(mark(&root, &shared, "notes.clear", &json!({"upto":[]})).is_err());
    // A regular note can be hidden by this viewing host's watermark.
    let ordinary = store
        .add(
            Note {
                host: "fixture".into(),
                title: "Done".into(),
                ..Default::default()
            },
            now + 1,
        )
        .unwrap();
    shared.publish(cache.snapshot(&root, &reg));
    mark(&root, &shared, "notes.clear", &json!({})).unwrap();
    assert!(store.seen().is_cleared(&ordinary));
    shared.publish(cache.snapshot(&root, &reg));
    let socket = root.join("endpoint.sock");
    let inventory = vega_herdr::mux::inventory::Published::default();
    inventory.publish(vega_herdr::mux::inventory::snapshot(Vec::new()));
    let _server = crate::api::start_model_server(
        &socket,
        inventory.clone(),
        "fixture".into(),
        || ("local".into(), None, None),
        false,
        shared.clone(),
        root.clone(),
    )
    .unwrap();
    let mut client = vega_api::Client::connect(&socket).unwrap();
    let hello = client.call("hello", json!({})).unwrap();
    for method in [
        "ui.want",
        "attention.get",
        "attention.watch",
        "machines.get",
        "machines.watch",
        "health.watch",
        "project.overview",
        "notes.list",
        "notes.read",
        "notes.clear",
        "notes.watch",
    ] {
        assert!(hello["methods"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m == method));
    }
    assert_eq!(hello["host"], "fixture");
    client.call("ui.register", json!({"kind":"scratch","host":hello["host"],"can":["toast"]})).unwrap();
    let mut machine_client = vega_api::Client::connect(&socket).unwrap();
    let machines = machine_client.call("machines.watch", json!({})).unwrap();
    assert_eq!(machines["sub"], 5);
    assert_eq!(machines["snapshot"]["rows"][0]["mux_backend"], "hc");
    let lease = client
        .call(
            "ui.want",
            json!({"client":"fixture","ttl_s":120,"projects":["org/project"]}),
        )
        .unwrap();
    assert_eq!(lease["ttl_s"], 120);
    assert!(lease["stream"].as_str().unwrap().ends_with("ui/state.json"));
    assert!(client.call("ui.want", json!({"ttl_s":301})).is_err());
    let attention = client
        .call("attention.watch", json!({"project":"org/project"}))
        .unwrap();
    assert_eq!(attention["sub"], 3);
    assert_eq!(attention["snapshot"]["schema"], 1);
    let notes = client.call("notes.watch", json!({})).unwrap();
    assert_eq!(notes["sub"], 4);
    client.call("inventory.watch", json!({})).unwrap();
    assert_eq!(
        client.call("machines.get", json!({})).unwrap()["rows"][0]["mux_backend"],
        "hc"
    );
    assert_eq!(
        client
            .call("notes.read", json!({"upto":{"fixture":ordinary.id}}))
            .unwrap()["cleared"],
        false
    );
    let mut changed = cache.snapshot(&root, &reg);
    changed["attention"]["rev"] = json!(100);
    changed["notes"]["rev"] = json!(100);
    changed["machines"]["rev"] = json!(100);
    shared.publish(changed.clone());
    changed["attention"]["rev"] = json!(101);
    changed["notes"]["rev"] = json!(101);
    changed["machines"]["rev"] = json!(101);
    shared.publish(changed);
    let mut next = vega_herdr::mux::inventory::snapshot(Vec::new());
    next.rev = "fixture-change".into();
    inventory.publish(next);
    let event = client.event().unwrap();
    assert_eq!(event.event, "attention.changed");
    assert_eq!(event.data["rev"], 101);
    let event = client.event().unwrap();
    assert_eq!(event.event, "inventory.changed");
    let event = client.event().unwrap();
    assert_eq!(event.event, "notes.changed");
    assert_eq!(event.data["rev"], 101);
    let event = machine_client.event().unwrap();
    assert_eq!(event.event, "machines.changed");
    assert_eq!(event.sub, 5);
    assert_eq!(event.data["rev"], 101);
    // Machine source errors change its revision, while source clocks do not.
    let before = cache.snapshot(&root, &reg);
    cache.sources.insert("machines".into(), json!({"error":"fixture unavailable","at_ms":1}));
    let failed_machines = cache.snapshot(&root, &reg);
    assert_ne!(before["machines"]["rev"], failed_machines["machines"]["rev"]);
    cache.sources.get_mut("machines").unwrap()["at_ms"] = json!(2);
    assert_eq!(failed_machines["machines"]["rev"], cache.snapshot(&root, &reg)["machines"]["rev"]);
    cache.sources.remove("machines");
    assert_eq!(before["machines"]["rev"], cache.snapshot(&root, &reg)["machines"]["rev"]);
    // Bad data reports its source and keeps good rows until their original expiry.
    fs::write(root.join("badges/v2/project.json"), "invalid").unwrap();
    let failed = cache.snapshot(&root, &reg);
    assert_eq!(failed["attention"]["rows"].as_array().unwrap().len(), 2);
    assert_eq!(failed["attention"]["errors"][0]["source"], "local");
    assert_ne!(failed["rev"], first["rev"]);
    for row in cache.attention.values_mut() {
        row["at"] = json!(now / 1000 - 61);
    }
    fs::remove_file(root.join("badges/remote/peer/project.json")).unwrap();
    let expired = cache.snapshot(&root, &reg);
    assert!(expired["attention"]["rows"].as_array().unwrap().is_empty());
    write_projection(&root.join("ui/state.json"), &expired).unwrap();
    assert_eq!(read(&root.join("ui/state.json")).unwrap(), expired);
    assert!(Shared::default().get("attention.get", &json!({})).is_err());
    demanded_source_processes(&root);
}

#[derive(Default)]
struct CountingOutput {
    state: usize,
    beats: Vec<u64>,
    observations: usize,
}
impl worker::ProjectionOutput for CountingOutput {
    fn observe(&mut self, _: &Value) {
        self.observations += 1;
    }
    fn write(&mut self, file: worker::ProjectionFile, value: &Value) -> std::io::Result<()> {
        match file {
            worker::ProjectionFile::State => self.state += 1,
            worker::ProjectionFile::Heartbeat => self.beats.push(value["at_ms"].as_u64().unwrap()),
        }
        Ok(())
    }
}
#[derive(Default)]
struct CountingSources {
    calls: Vec<Source>,
}
impl worker::Sources for CountingSources {
    fn read(&mut self, source: &Source) -> Result<Value, String> {
        self.calls.push(source.clone());
        Ok(json!([]))
    }
}
#[test]
fn idle_minute_has_no_sources_builds_publications_or_writes() {
    let mut schedule = Schedule::default();
    let mut sources = CountingSources::default();
    let mut cache = Cache::default();
    let mut writer = ProjectionWriter::default();
    let mut output = CountingOutput::default();
    for now in (0..60_000).step_by(100) {
        worker::refresh_sources(&mut schedule, now, None, &mut cache, &mut sources);
        writer
            .tick(
                None,
                now,
                now,
                || panic!("idle model was built"),
                &mut output,
            )
            .unwrap();
    }
    assert!(sources.calls.is_empty());
    assert_eq!(output.state, 0);
    assert!(output.beats.is_empty());
    assert_eq!(output.observations, 0);
}
#[test]
fn unchanged_projection_only_beats_and_material_changes_are_spaced() {
    let mut writer = ProjectionWriter::default();
    let mut output = CountingOutput::default();
    for now in (0..60_000).step_by(100) {
        writer
            .tick(
                Some(120_000 - now),
                now,
                now,
                || json!({"schema":1,"rev":"same","at_ms":now}),
                &mut output,
            )
            .unwrap();
    }
    assert_eq!(output.state, 1);
    assert_eq!(output.beats, (0..60_000).step_by(5000).collect::<Vec<_>>());
    let count = output.state;
    writer
        .tick(
            Some(60_000),
            60_000,
            60_000,
            || json!({"rev":"changed","at_ms":60_000}),
            &mut output,
        )
        .unwrap();
    writer
        .tick(
            Some(60_000),
            60_100,
            60_100,
            || panic!("scanned twice inside two seconds"),
            &mut output,
        )
        .unwrap();
    assert_eq!(output.state, count + 1);
    writer
        .tick(
            None,
            120_000,
            120_000,
            || panic!("expired lease built model"),
            &mut output,
        )
        .unwrap();
    assert_eq!(output.state, count + 1);
}
#[test]
fn leases_reads_and_watch_lifetimes_bound_project_work() {
    let mut demand = Demand::default();
    demand
        .want(
            0,
            &json!({"client":"first","ttl_s":120,"projects":["org/active"]}),
        )
        .unwrap();
    let mut schedule = Schedule::default();
    let interest = demand.active(0).unwrap().0;
    assert!(schedule
        .due(0, Some(&interest))
        .contains(&Source::Beads("org/active".into())));
    assert!(schedule.due(59_999, Some(&interest)).is_empty());
    assert!(schedule
        .due(60_000, Some(&interest))
        .contains(&Source::Beads("org/active".into())));
    assert!(demand.active(120_000).is_none());
    demand.read(120_000, "project.overview", &json!({"project":"org/other"}));
    assert_eq!(
        demand.active(120_000).unwrap().0.projects,
        BTreeSet::from(["org/other".into()])
    );
    assert!(demand.active(150_000).is_none());
    demand.watch(1, "attention.watch", &json!({}));
    assert!(demand.active(500_000).is_some());
    demand.disconnect(1);
    assert!(demand.active(500_000).is_none());
    assert!(demand.want(0, &json!({"ttl_s":301})).is_err());
}

fn demanded_source_processes(root: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let bin = root.join("source-bin");
    fs::create_dir_all(&bin).unwrap();
    let scripts=[
        ("hc","#!/bin/sh\nIFS= read -r request\nprintf 'hc\\n' >> \"$VEGA_SOURCE_LOG\"\nprintf '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"machines\":[]}}\\n'\n"),
        ("token-burn","#!/bin/sh\nprintf 'quota\\n' >> \"$VEGA_SOURCE_LOG\"\nprintf '[]\\n'\n"),
        ("bd","#!/bin/sh\nprintf 'bd:%s\\n' \"$PWD\" >> \"$VEGA_SOURCE_LOG\"\nprintf '{\"summary\":{\"open_issues\":2}}\\n'\n")];
    for (name, body) in scripts {
        let path = bin.join(name);
        fs::write(&path, body).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let log = root.join("source-processes");
    std::env::set_var("PATH", &bin);
    std::env::set_var("VEGA_SOURCE_LOG", &log);
    std::env::set_var("VEGA_TOKEN_BURN", bin.join("token-burn"));
    for name in ["active", "unrequested"] {
        let dir = root.join(name);
        let common = dir.join(".git");
        fs::create_dir_all(&common).unwrap();
        let project = vega_bd_sync::store::Project {
            key: format!("org/{name}"),
            common,
            dir: dir.clone(),
            database: name.into(),
            remote: String::new(),
            bd: bin.join("bd"),
            data: dir.join(".beads/dolt"),
            since: 0,
            resumed: 0,
        };
        assert!(vega_bd_sync::store::save_project(&project));
    }
    let mut schedule = Schedule::default();
    let mut cache = Cache::default();
    let mut sources = LiveSources;
    for now in (0..60_000).step_by(1000) {
        worker::refresh_sources(&mut schedule, now, None, &mut cache, &mut sources);
    }
    assert!(!log.exists());
    let mut guarded = worker::DemandedSources {
        shared: Shared::default(),
    };
    assert!(worker::Sources::read(&mut guarded, &Source::Machines).is_err());
    assert!(!log.exists());
    let mut demand = Demand::default();
    demand
        .want(60_000, &json!({"ttl_s":120,"projects":["org/active"]}))
        .unwrap();
    for now in (60_000..180_000).step_by(1000) {
        let interest = demand.active(now).map(|d| d.0);
        worker::refresh_sources(
            &mut schedule,
            now,
            interest.as_ref(),
            &mut cache,
            &mut sources,
        );
    }
    let lines = fs::read_to_string(&log).unwrap();
    let lines: Vec<_> = lines.lines().collect();
    assert_eq!(lines.len(), 8, "{lines:?}");
    assert_eq!(lines.iter().filter(|l| **l == "hc").count(), 2);
    assert_eq!(lines.iter().filter(|l| **l == "quota").count(), 4);
    assert_eq!(lines.iter().filter(|l| l.starts_with("bd:")).count(), 2);
    assert!(lines.iter().all(|l| !l.contains("unrequested")));
    assert_eq!(cache.beads.len(), 1);
}

#[test]
fn freshness_and_countdowns_do_not_change_material_revision() {
    let first = json!({"at":1,"at_ms":1,"polled":1,"sample_age":1,"resets_in":100,"runs_out_in":50,"value":1});
    let next = json!({"at":2,"at_ms":2,"polled":2,"sample_age":2,"resets_in":99,"runs_out_in":49,"value":1});
    assert_eq!(revision(&first), revision(&next));
    assert_ne!(revision(&first), revision(&json!({"value":2})));
}

#[test]
fn only_explicit_fresh_toast_leases_offer_toast() {
    let mut demand = Demand::default();
    demand.read(0, "attention.get", &json!({}));
    demand.watch(1, "attention.watch", &json!({}));
    demand.want(0, &json!({"client":"overview","ttl_s":300})).unwrap();
    assert!(!demand.toast_reader(0));
    assert!(demand.want(0, &json!({"ttl_s":120,"toast":"yes"})).is_err());
    demand.want(0, &json!({"client":"status","ttl_s":1,"toast":true})).unwrap();
    assert!(demand.toast_reader(999));
    assert!(!demand.toast_reader(1000));
    assert!(demand.active(1000).is_some(), "other data demand stays active");
    demand.want(1000, &json!({"client":"status","ttl_s":1,"toast":true})).unwrap();
    demand.want(1001, &json!({"client":"status","ttl_s":0})).unwrap();
    assert!(!demand.toast_reader(1001));
}


#[test]
fn machine_watch_demand_stops_at_disconnect_and_shares_source_schedule() {
    let mut demand = Demand::default();
    let mut schedule = Schedule::default();
    assert!(schedule.due(0, None).is_empty());
    demand.watch(1, "machines.watch", &json!({}));
    demand.watch(2, "machines.watch", &json!({}));
    let interest = demand.active(0).unwrap().0;
    assert_eq!(schedule.due(0, Some(&interest)), [Source::Machines]);
    assert!(schedule.due(59_999, Some(&interest)).is_empty());
    assert_eq!(schedule.due(60_000, Some(&interest)), [Source::Machines]);
    demand.disconnect(1);
    assert!(demand.active(60_001).is_some());
    demand.disconnect(2);
    assert!(demand.active(60_002).is_none());
    assert!(schedule.due(120_000, None).is_empty());
}


#[test]
fn ready_machine_watch_does_not_leave_a_read_lease_after_disconnect() {
    let shared = Shared::default();
    shared.publish(json!({"rev":1,"machines":{"rev":1,"rows":[]}}));
    assert!(shared.request("machines.watch", &json!({})).is_ok());
    assert!(shared.active().is_none());
    let connection = shared.connection(1);
    shared.watch(1, "machines.watch", &json!({}));
    assert!(shared.active().unwrap().0.machines);
    drop(connection);
    assert!(shared.active().is_none());
    let cold = Shared::default();
    assert!(cold.request("machines.watch", &json!({})).is_err());
    assert!(cold.active().unwrap().0.machines, "failed setup warms the cache");
}

#[test]
fn partial_start_stops_and_joins_the_first_worker() {
    let root = tempfile::tempdir().unwrap();
    let shared = Shared::default();
    let (started, running) = std::sync::mpsc::channel();
    let (finished, stopped) = std::sync::mpsc::channel();
    let mut first = true;
    let result = start_with_spawner(
        root.path().into(), shared.clone(), Default::default(),
        |name, work| {
            if !first {
                running.recv_timeout(Duration::from_secs(10)).unwrap();
                return Err(std::io::Error::other("injected second spawn failure"));
            }
            first = false;
            let started = started.clone();
            let finished = finished.clone();
            std::thread::Builder::new().name(name.into()).spawn(move || {
                started.send(()).unwrap();
                work();
                finished.send(()).unwrap();
            })
        },
    );
    assert!(result.is_err());
    let joined = stopped.try_recv().is_ok();
    // Also clean up the worker when testing the pre-fix implementation.
    shared.control.0.lock().unwrap().stopped = true;
    shared.notify();
    if !joined {
        stopped.recv_timeout(Duration::from_secs(10)).unwrap();
    }
    assert!(joined, "partial startup returned before the first worker exited");
}

#[test]
#[cfg(unix)]
fn central_overview_discards_stale_health_and_counts_on_failure() {
    use std::{os::unix::fs::PermissionsExt, process::Command};
    const CHILD: &str = "VEGA_CENTRAL_OVERVIEW_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path().canonicalize().unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "read_model::tests::central_overview_discards_stale_health_and_counts_on_failure",
                "--nocapture",
            ])
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", home.display()))
            .env("HOME", &home)
            .env("VEGA_POST_HOST", "fixture")
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(home.join("done").exists());
        return;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    fs::create_dir_all(home.join(".config/vega")).unwrap();
    fs::write(home.join(".config/vega/bd-central.toml"), "").unwrap();
    let dir = home.join("project");
    assert!(Command::new("git")
        .args(["init", "-q"])
        .arg(&dir)
        .status()
        .unwrap()
        .success());
    let resolved = vega_herdr::project::resolve(&dir, "fixture").unwrap();
    let key = resolved.id.to_string();
    let common = resolved.location.common_dir;
    let project = vega_bd_sync::Project {
        key: key.clone(),
        common: common.clone(),
        dir: dir.clone(),
        database: "TEST".into(),
        remote: String::new(),
        bd: "unused".into(),
        data: home.join("client/.beads/dolt"),
        since: 0,
        resumed: 0,
    };
    assert!(vega_bd_sync::store::save_project(&project));
    let bin = home.join("vega-bd");
    fs::write(&bin,r#"#!/bin/sh
if [ "$*" = "status --json" ]; then cat "$HOME/health"
elif [ "$*" = "run --require-central -- status --json --readonly" ]; then echo '{"summary":{"open_issues":7}}'
else exit 1
fi
"#).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.join("health"),json!({"schema":2,"mode":"central","endpoint":"sql.example:3306",
        "projects":[{"project":key,"common_dir":common,"checkout":dir,"database":"TEST","state":"ok","project_id":"assigned"}]}).to_string()).unwrap();
    let mut cache = Cache::default();
    let due = [Source::Sync, Source::Beads(key.clone())];
    cache.refresh(&due, &mut LiveSources);
    assert_eq!(cache.sync[0]["state"], "ok");
    assert_eq!(cache.sync[0]["endpoint"], "sql.example:3306");
    assert_eq!(cache.beads[&key]["open_issues"], 7);
    fs::write(bin, "#!/bin/sh\nexit 1\n").unwrap();
    cache.refresh(&due, &mut LiveSources);
    assert!(cache.sync.is_null());
    assert!(!cache.beads.contains_key(&key));
    assert!(cache.sources["beads_sync"]["error"].is_string());
    fs::write(home.join("done"), "").unwrap();
}
