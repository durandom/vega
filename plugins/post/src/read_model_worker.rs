//! Source adapters and material-only projection writes.
use super::*;

pub(super) trait Sources {
    fn read(&mut self, source: &Source) -> Result<Value, String>;
}
pub(super) struct LiveSources;
pub(super) struct DemandedSources {
    pub shared: Shared,
}
impl Sources for DemandedSources {
    fn read(&mut self, source: &Source) -> Result<Value, String> {
        let Some((interest, _)) = self.shared.active() else {
            return Err("source no longer demanded".into());
        };
        let wanted = match source {
            Source::Machines => interest.machines,
            Source::Notes => interest.notes,
            Source::Capacity | Source::Ci | Source::Sync => interest.overview,
            Source::Beads(project) => interest.projects.contains(project),
        };
        if !wanted {
            return Err("source no longer demanded".into());
        }
        LiveSources.read(source)
    }
}
impl Sources for LiveSources {
    fn read(&mut self, source: &Source) -> Result<Value, String> {
        match source {
            Source::Machines => vega_herdr::mux::current().and_then(|m| m.machines())
                .map(|rows| json!(rows.into_iter().map(|m|json!({"name":m.name,"state":m.state,"target":m.target,"host":m.host,"via":m.via})).collect::<Vec<_>>())).map_err(|e|e.message),
            Source::Notes => {
                if registry().lock().unwrap().at_ms == 0 {return Err("registry not observed yet".into());}
                vega_registry::read_notes_blocking(Duration::from_secs(4)).map(|rows|json!(rows.iter().map(Note::to_json).collect::<Vec<_>>()))
            }
            Source::Capacity => Ok(capacity()),
            Source::Ci => Ok(ci()),
            Source::Sync if !crate::bdsync::enabled() => {
                let report = vega_bd_sync::central::report()?;
                Ok(Value::Array(report.projects.into_iter().map(|row| {
                    let mut data = json!(row);
                    data["mode"] = json!("central");
                    data["endpoint"] = json!(report.endpoint);
                    data
                }).collect()))
            }
            Source::Sync => Ok(json!(vega_bd_sync::store::projects().iter().map(|p| {
                let state=vega_bd_sync::store::state(&p.key,&p.common);
                json!({"project":p.key,"state":state.label(p),"conflict":if state.is_stopped(p) {state.stop_reason.as_deref()} else {None},"error":state.error,"head":state.head,"ahead":state.ahead,"behind":state.behind})
            }).collect::<Vec<_>>())),
            Source::Beads(project) if !crate::bdsync::enabled() => central_summary(project),
            Source::Beads(project) => {
                let p=vega_bd_sync::store::projects().into_iter().find(|p|p.key == *project).ok_or("project has no registered local Beads store")?;
                // Read-only. Use the already registered binary and checkout, without
                // another project-resolution/git probe on every refresh.
                let mut command=vega_bd_sync::bd::bd(&p,"ui-read-model");command.args(["status","--json"]);
                let result=vega_bd_sync::bd::run(command,Duration::from_secs(3));
                if !result.ok {return Err("bd status unavailable".into());}
                result.out.find('{').and_then(|at|serde_json::Deserializer::from_str(&result.out[at..]).into_iter::<Value>().next().and_then(Result::ok))
                    .map(|value|value["summary"].clone()).filter(|value|!value.is_null()).ok_or("bd status returned no summary".into())
            }
        }
    }
}

// A claimed member may use a coordination project's database. Let the
// client choose it from the validated member checkout, never an arbitrary clone.
fn central_summary(project: &str) -> Result<Value, String> {
    let location = vega_herdr::state::project_uac_location(project)
        .or_else(|| {
            let mut matches = vega_bd_sync::store::projects()
                .into_iter()
                .filter(|p| p.key == project);
            let p = matches.next()?;
            matches
                .next()
                .is_none()
                .then_some(vega_herdr::project::RepoLocation {
                    checkout: p.dir,
                    common_dir: p.common,
                })
        })
        .ok_or("no unique local Beads checkout")?;
    let here = vega_herdr::project::resolve(&location.checkout, &vega_herdr::state::post_host())
        .map_err(|_| "Beads checkout unavailable")?;
    if here.id.as_str() != project || here.location.common_dir != location.common_dir {
        return Err("Beads checkout identity changed".into());
    }
    let out = vega_herdr::output_within(
        crate::central_reads::command()
            .args(["status", "--json", "--readonly"])
            .current_dir(location.checkout)
            .env("BEADS_ACTOR", "ui-read-model"),
        Duration::from_secs(5),
    )
    .ok()
    .flatten()
    .filter(|out| out.status.success())
    .ok_or("central bd status unavailable")?;
    let text = vega_plugin::unwrap_bd_envelope(&String::from_utf8_lossy(&out.stdout));
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("summary").filter(|s| s.is_object()).cloned())
        .ok_or_else(|| "central bd status returned no summary".into())
}

// Freshness metadata travels in a small heartbeat; timestamp renewals never
// replace the large material snapshot or its shared value.
pub(super) fn metadata(snapshot: &Value) -> Value {
    let mut capacity_times = BTreeMap::new();
    let mut ci_polled = BTreeMap::new();
    if let Some(projects) = snapshot["projects"].as_object() {
        for (project, view) in projects {
            for row in view["capacity"]["windows"].as_array().into_iter().flatten() {
                let key = json!([
                    row["provider"],
                    row["account_id"],
                    row["window"],
                    row["scope"]
                ])
                .to_string();
                capacity_times.insert(key,json!({"sample_age":row["sample_age"],"resets_in":row["resets_in"],"runs_out_in":row["runs_out_in"],"credits_observed_at":row["credits"]["observed_at"]}));
            }
            for row in view["ci"].as_array().into_iter().flatten() {
                ci_polled.insert(
                    json!([project, row["target"]]).to_string(),
                    row["polled"].clone(),
                );
            }
        }
    }
    let attention: BTreeMap<_, _> = snapshot["attention"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            (
                format!(
                    "{}/{}",
                    r["machine"].as_str().unwrap_or(""),
                    r["project"].as_str().unwrap_or("")
                ),
                r["at"].clone(),
            )
        })
        .collect();
    let keychains: BTreeMap<_, _> = snapshot["machines"]["keychains"]["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["host"].as_str()?.to_owned(), r["at"].clone())))
        .collect();
    json!({"at_ms":snapshot["at_ms"],"health":snapshot["health"],"sources":snapshot["sources"],"attention_at":attention,
        "keychain_at":snapshot["machines"]["keychains"]["at"],"keychains_at":keychains,"capacity_times":capacity_times,"ci_polled":ci_polled})
}
pub(super) fn overlay_metadata(snapshot: &mut Value, meta: &Value) {
    if snapshot.is_null() || meta.is_null() {
        return;
    }
    snapshot["at_ms"] = meta["at_ms"].clone();
    snapshot["sources"] = meta["sources"].clone();
    if !meta["health"].is_null() {
        snapshot["health"] = meta["health"].clone();
    }
    if let Some(projects) = snapshot["projects"].as_object_mut() {
        for (project, view) in projects {
            view["sources"] = meta["sources"].clone();
            if let Some(rows) = view
                .get_mut("capacity")
                .and_then(|v| v.get_mut("windows"))
                .and_then(Value::as_array_mut)
            {
                for row in rows {
                    let key = json!([
                        row["provider"],
                        row["account_id"],
                        row["window"],
                        row["scope"]
                    ])
                    .to_string();
                    if let Some(times) = meta["capacity_times"].get(&key) {
                        for name in ["sample_age", "resets_in", "runs_out_in"] {
                            row[name] = times[name].clone();
                        }
                        if row["credits"].is_object() {
                            row["credits"]["observed_at"] = times["credits_observed_at"].clone();
                        }
                    }
                }
            }
            if let Some(rows) = view["ci"].as_array_mut() {
                for row in rows {
                    if let Some(polled) =
                        meta["ci_polled"].get(json!([project, row["target"]]).to_string())
                    {
                        row["polled"] = polled.clone();
                    }
                }
            }
        }
    }
    if let Some(rows) = snapshot["attention"]["rows"].as_array_mut() {
        for row in rows {
            let key = format!(
                "{}/{}",
                row["machine"].as_str().unwrap_or(""),
                row["project"].as_str().unwrap_or("")
            );
            if let Some(at) = meta["attention_at"].get(&key) {
                row["at"] = at.clone();
            }
        }
    }
    let keys = &mut snapshot["machines"]["keychains"];
    if keys.is_object() {
        keys["at"] = meta["keychain_at"].clone();
        if let Some(rows) = keys["rows"].as_array_mut() {
            for row in rows {
                if let Some(at) = row["host"]
                    .as_str()
                    .and_then(|host| meta["keychains_at"].get(host))
                {
                    row["at"] = at.clone();
                }
            }
        }
    }
    if let Some(rows) = snapshot["machines"]["rows"].as_array_mut() {
        for row in rows {
            if let Some(at) = row["name"]
                .as_str()
                .and_then(|host| meta["keychains_at"].get(host))
            {
                if row["keychain"].is_object() {
                    row["keychain"]["at"] = at.clone();
                }
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ProjectionFile {
    State,
    Heartbeat,
}
pub(super) trait ProjectionOutput {
    fn observe(&mut self, _meta: &Value) {}
    fn write(&mut self, file: ProjectionFile, value: &Value) -> std::io::Result<()>;
}
pub(super) struct Files<'a> {
    pub root: &'a Path,
    pub shared: &'a Shared,
}
impl ProjectionOutput for Files<'_> {
    fn observe(&mut self, meta: &Value) {
        *self.shared.metadata.lock().unwrap() = meta.clone();
    }
    fn write(&mut self, file: ProjectionFile, value: &Value) -> std::io::Result<()> {
        let path = self.root.join(match file {
            ProjectionFile::State => "ui/state.json",
            ProjectionFile::Heartbeat => "ui/state.rev",
        });
        write_projection(&path, value)?;
        if file == ProjectionFile::State {
            self.shared.publish(value.clone());
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct ProjectionWriter {
    published: Option<Value>,
    last_write: Option<u64>,
    last_beat: Option<u64>,
    last_scan: Option<u64>,
    snapshot: Value,
    meta: Value,
}
impl ProjectionWriter {
    // No demand means no source/build callback, publication or write. All clocks
    // are supplied so idle minutes and cadence are tested without real sleeps.
    pub fn tick(
        &mut self,
        demand: Option<u64>,
        now: u64,
        wall: u64,
        build: impl FnOnce() -> Value,
        output: &mut impl ProjectionOutput,
    ) -> std::io::Result<()> {
        let Some(remaining) = demand else {
            return Ok(());
        };
        if self
            .last_scan
            .is_none_or(|last| now.saturating_sub(last) >= FAST_GAP)
        {
            self.snapshot = build();
            self.meta = metadata(&self.snapshot);
            self.last_scan = Some(now);
            output.observe(&self.meta);
        }
        if self.snapshot.is_null() {
            return Ok(());
        }
        if self.published.as_ref() != Some(&self.snapshot["rev"])
            && self
                .last_write
                .is_none_or(|last| now.saturating_sub(last) >= FAST_GAP)
        {
            output.write(ProjectionFile::State, &self.snapshot)?;
            self.published = Some(self.snapshot["rev"].clone());
            self.last_write = Some(now);
        }
        if self.published.is_some()
            && self
                .last_beat
                .is_none_or(|last| now.saturating_sub(last) >= BEAT_GAP)
        {
            let beat = json!({"schema":1,"active":true,"rev":self.published,"at_ms":wall,"valid_until_ms":wall+remaining.min(15_000),"metadata":self.meta});
            output.write(ProjectionFile::Heartbeat, &beat)?;
            self.last_beat = Some(now);
        }
        Ok(())
    }
    pub fn wait_ms(&self, now: u64) -> u64 {
        [
            self.last_scan
                .map(|last| FAST_GAP.saturating_sub(now.saturating_sub(last))),
            self.last_beat
                .map(|last| BEAT_GAP.saturating_sub(now.saturating_sub(last))),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(FAST_GAP)
        .max(1)
    }
}

pub(super) fn refresh_sources(
    schedule: &mut Schedule,
    now: u64,
    demand: Option<&Interest>,
    cache: &mut Cache,
    sources: &mut impl Sources,
) -> bool {
    let due = schedule.due(now, demand);
    if due.is_empty() {
        return false;
    }
    cache.refresh(&due, sources);
    true
}
