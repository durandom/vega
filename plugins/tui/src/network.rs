use crate::model::{clean, Section};
use serde_json::{json, Value};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use vega_api::Client;

pub enum Command {
    Human(u64),
    Focus {
        epoch: u64,
        terminal: String,
    },
    ToastDone {
        epoch: u64,
        request: u64,
        shown: bool,
    },
    Stop,
}
#[derive(Debug)]
pub enum Update {
    Connected(u64),
    Disconnected,
    Section(Section, Value),
    Failed(Section, String),
    Status(String),
    Toast {
        epoch: u64,
        request: u64,
        message: String,
    },
}

/// The sole socket owner. The UI never waits for a network call to finish.
pub fn spawn(path: PathBuf, host: Option<String>) -> (Sender<Command>, Receiver<Update>) {
    let (commands, rx) = mpsc::channel();
    let (tx, updates) = mpsc::channel();
    thread::spawn(move || worker(&path, host.as_deref(), rx, tx));
    (commands, updates)
}

fn worker(path: &Path, host: Option<&str>, commands: Receiver<Command>, updates: Sender<Update>) {
    let mut backoff = Duration::from_millis(100);
    loop {
        let result = Session::open(path, host, updates.clone()).and_then(|mut s| {
            backoff = Duration::from_millis(100);
            loop {
                while let Ok(command) = commands.try_recv() {
                    if matches!(command, Command::Stop) {
                        return Ok(());
                    }
                    s.command(command)?;
                }
                s.tick()?;
            }
        });
        if result.is_ok() || updates.send(Update::Disconnected).is_err() {
            return;
        }
        // Do not replay focus or completion mutations after a lost reply. Input
        // while offline is not sent later as fresh activity on a new connection.
        let until = Instant::now() + backoff;
        loop {
            match commands.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(Command::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                Ok(Command::Focus { .. }) => {
                    let _ =
                        updates.send(Update::Status("vegad not reachable; focus not sent".into()));
                }
                Ok(_) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => break,
            }
        }
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

struct Session {
    epoch: u64,
    client: Client,
    updates: Sender<Update>,
    watches: [bool; 5],
    supported: [bool; 5],
    retry_at: Instant,
    health_at: Instant,
    machines_at: Instant,
}
const WATCHES: [(&str, Section); 5] = [
    ("inventory.watch", Section::Inventory),
    ("attention.watch", Section::Attention),
    ("notes.watch", Section::Notes),
    ("health.watch", Section::Health),
    ("machines.watch", Section::Machines),
];
impl Session {
    fn open(path: &Path, host: Option<&str>, updates: Sender<Update>) -> io::Result<Self> {
        let mut client = Client::connect(path)?;
        let supported =
            WATCHES.map(|(method, _)| client.hello().methods.iter().any(|m| m == method));
        let host = host
            .or(client.hello().host.as_deref())
            .unwrap_or("local")
            .to_owned();
        client.call(
            "ui.register",
            json!({"kind":"tui","host":host,"can":["toast"]}),
        )?;
        let now = Instant::now();
        static NEXT_EPOCH: AtomicU64 = AtomicU64::new(1);
        let mut s = Self {
            epoch: NEXT_EPOCH.fetch_add(1, Ordering::Relaxed),
            client,
            updates,
            watches: [false; 5],
            supported,
            retry_at: now,
            health_at: now,
            machines_at: now,
        };
        s.send(Update::Connected(s.epoch))?;
        s.refresh(now)?;
        Ok(s)
    }
    fn send(&self, update: Update) -> io::Result<()> {
        self.updates
            .send(update)
            .map_err(|_| io::Error::other("TUI closed"))
    }
    fn read(&mut self, method: &str, section: Section, watch: bool) -> io::Result<bool> {
        match self.client.call(method, json!({})) {
            Ok(value) => {
                self.send(Update::Section(
                    section,
                    if watch {
                        value["snapshot"].clone()
                    } else {
                        value
                    },
                ))?;
                Ok(true)
            }
            Err(e) if api_error(&e) => {
                self.send(Update::Failed(section, clean(&e.to_string())))?;
                Ok(false)
            }
            Err(e) => Err(e),
        }
    }
    fn refresh(&mut self, now: Instant) -> io::Result<()> {
        if now >= self.retry_at {
            for (i, (method, section)) in WATCHES.iter().enumerate() {
                if !self.watches[i] && (i < 3 || self.supported[i]) {
                    self.watches[i] = self.read(method, *section, true)?;
                }
            }
            self.retry_at = now + Duration::from_secs(5);
        }
        if !self.supported[3] && now >= self.health_at {
            self.read("health", Section::Health, false)?;
            self.health_at = now + Duration::from_secs(5);
        }
        if !self.supported[4] && now >= self.machines_at {
            self.read("machines.get", Section::Machines, false)?;
            self.machines_at = now + Duration::from_secs(60);
        }
        Ok(())
    }
    fn tick(&mut self) -> io::Result<()> {
        self.refresh(Instant::now())?;
        if !self.client.wait_event(Duration::from_millis(50))? {
            return Ok(());
        }
        let event = self.client.event()?;
        match (event.event.as_str(), event.sub) {
            ("inventory.changed", 1) => self.send(Update::Section(Section::Inventory, event.data)),
            ("attention.changed", 3) => self.send(Update::Section(Section::Attention, event.data)),
            ("notes.changed", 4) => self.send(Update::Section(Section::Notes, event.data)),
            ("health.changed", 6) => self.send(Update::Section(Section::Health, event.data)),
            ("machines.changed", 5) => self.send(Update::Section(Section::Machines, event.data)),
            ("ui.toast", 2) => {
                let request = event.data["request"]
                    .as_u64()
                    .ok_or_else(|| io::Error::other("toast missing request"))?;
                let title = crate::model::text(&event.data["title"]);
                let body = crate::model::text(&event.data["body"]);
                self.send(Update::Toast {
                    epoch: self.epoch,
                    request,
                    message: format!("{title}: {body}"),
                })
            }
            _ => Ok(()), // Heartbeats and future additive events do not redraw.
        }
    }
    fn command(&mut self, command: Command) -> io::Result<()> {
        let (method, params, label) = match command {
            Command::Human(at) => ("ui.event", json!({"event":"human","at":at}), None),
            Command::Focus { epoch, terminal } => {
                if epoch != self.epoch {
                    return Ok(());
                }
                (
                    "ui.focus",
                    json!({"terminal":terminal}),
                    Some(format!("focus {terminal}")),
                )
            }
            Command::ToastDone {
                epoch,
                request,
                shown,
            } => {
                if epoch != self.epoch {
                    return Ok(());
                }
                let mut params = json!({"event":"done","request":request});
                if !shown {
                    params["error"] = json!({"code":"ui_unavailable","message":"terminal too small to display toast","hint":"enlarge the terminal"});
                }
                ("ui.event", params, None)
            }
            Command::Stop => return Ok(()),
        };
        match self.client.call(method, params) {
            Ok(_) => {
                if let Some(label) = label {
                    self.send(Update::Status(format!("{label}: done")))?;
                }
            }
            Err(e) if api_error(&e) => self.send(Update::Status(clean(&e.to_string())))?,
            Err(e) => return Err(e),
        }
        Ok(())
    }
}
fn api_error(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|e| e.is::<vega_api::ApiError>())
}

#[cfg(test)]
#[path = "network_test.rs"]
mod tests;
