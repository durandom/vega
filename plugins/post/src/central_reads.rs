//! Central SQL reads from the relay's metadata pass. Never wait for Git,
//! decryption or bd on the relay thread. The next pass consumes each result
//! once, only for the same caller, location and question.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use vega_herdr::project::RepoLocation;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Query {
    owner: String,
    dir: PathBuf,
    expected: Option<(String, PathBuf)>,
    bead: Option<String>,
}

pub fn command() -> std::process::Command {
    let mut cmd = vega_herdr::service_config::central_bd_command();
    cmd.env("VEGA_BD_BACKGROUND_READ", "1");
    cmd
}

impl Query {
    fn read(&self) -> Option<String> {
        if let Some((key, common)) = &self.expected {
            let here =
                vega_herdr::project::resolve(&self.dir, &vega_herdr::state::post_host()).ok()?;
            if here.id.as_str() != key || here.location.common_dir != *common {
                return None;
            }
        }
        let mut cmd = command();
        if let Some(id) = &self.bead {
            cmd.args(["show", id]);
        } else {
            cmd.args([
                "list",
                "--label-any",
                &format!(
                    "{},{}",
                    vega_herdr::badges::TRACKER_LABEL,
                    vega_herdr::badges::DECISION_LABEL
                ),
                "--limit",
                "0",
            ]);
        }
        let out = vega_herdr::output_within(
            cmd.args(["--json", "--readonly"]).current_dir(&self.dir),
            crate::PARK_BD_TIMEOUT,
        )
        .ok()??;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

type Job = (Query, mpsc::Sender<Option<String>>, Instant);
type Pending = HashMap<Query, (Instant, mpsc::Receiver<Option<String>>)>;
const MAX_AGE: Duration = Duration::from_secs(60);

fn pool() -> &'static mpsc::SyncSender<Job> {
    static POOL: OnceLock<mpsc::SyncSender<Job>> = OnceLock::new();
    POOL.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Job>(64);
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let rx = rx.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("vega-bd-read".into())
                .spawn(move || loop {
                    let job = rx.lock().unwrap_or_else(|e| e.into_inner()).recv();
                    let Ok((query, reply, at)) = job else { break };
                    if at.elapsed() < MAX_AGE {
                        let _ = reply.send(query.read());
                    }
                })
            {
                crate::log(&format!("central Beads: cannot start reader: {e}"));
            }
        }
        tx
    })
}

/// Ok(None) means pending. A failed read cannot establish closure.
fn poll(query: Query) -> Result<Option<String>, ()> {
    static PENDING: OnceLock<Mutex<Pending>> = OnceLock::new();
    let mut pending = PENDING
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    pending.retain(|_, (at, _)| at.elapsed() < MAX_AGE);
    if let Some((_, rx)) = pending.get(&query) {
        let answer = rx.try_recv();
        if matches!(answer, Err(mpsc::TryRecvError::Empty)) {
            return Ok(None);
        }
        pending.remove(&query);
        return answer.ok().flatten().map(Some).ok_or_else(|| {
            static FAILED: std::sync::Once = std::sync::Once::new();
            FAILED.call_once(|| {
                crate::log("central Beads: background read failed, check vega bd status")
            });
        });
    }
    let (tx, rx) = mpsc::channel();
    let at = Instant::now();
    pool().try_send((query.clone(), tx, at)).map_err(|_| {
        static BUSY: std::sync::Once = std::sync::Once::new();
        BUSY.call_once(|| crate::log("central Beads: reader queue unavailable, retrying later"));
    })?;
    pending.insert(query, (at, rx));
    Ok(None)
}

pub fn closed(
    owner: String,
    dir: &Path,
    bead: &str,
    expected: Option<(&str, &Path)>,
) -> Result<Option<bool>, ()> {
    let output = poll(Query {
        owner,
        dir: dir.into(),
        bead: Some(bead.into()),
        expected: expected.map(|(key, common)| (key.into(), common.into())),
    })?;
    output
        .map(|text| crate::bead_closed(&text).ok_or(()))
        .transpose()
}

pub fn decisions(key: &str, location: &RepoLocation) -> Option<Vec<vega_herdr::badges::Decision>> {
    let text = poll(Query {
        owner: "decisions".into(),
        dir: location.checkout.clone(),
        bead: None,
        expected: Some((key.to_owned(), location.common_dir.clone())),
    })
    .ok()??;
    vega_herdr::badges::decisions(&vega_plugin::unwrap_bd_envelope(&text))
}
