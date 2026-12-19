//! Parentless UACs have no sentinel silence record. Check the visible
//! turn on a serial worker and discard replies to superseded claims.
use super::{asking_dialog, screen, supervise, Layout};
use std::collections::HashMap;
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};
use tokio::sync::oneshot::{self, error::TryRecvError};
use vega_herdr::{
    badges::Waiting,
    dialog,
    state::{self, Mode},
};

#[derive(PartialEq, Eq)]
struct Turn {
    project: String,
    claimed: i64,
    name: String,
    harness: String,
    status: String,
    completed: u64,
}

#[derive(Debug)]
enum Sample {
    Retry,
    Quiet,
    Hand(Waiting),
}

struct Job {
    pane: String,
    name: String,
    status: String,
    reply: oneshot::Sender<Sample>,
}

impl Job {
    fn classify(&self, raw: Option<&str>) -> Sample {
        let Some(raw) = raw else { return Sample::Retry };
        let (attention, title) = if let Some(d) = dialog::classify(raw, "", &self.status) {
            let Some(a) = asking_dialog(&d).0 else {
                return Sample::Quiet;
            };
            (a.as_str(), format!("{}: {}", d.kind.as_str(), d.title))
        } else if matches!(self.status.as_str(), "idle" | "done") {
            let Some(end) = supervise::read_turn_end(raw) else {
                return Sample::Retry;
            };
            let Some(q) = end.question else {
                return Sample::Quiet;
            };
            ("asking", format!("asks: {q}"))
        } else {
            return Sample::Quiet;
        };
        Sample::Hand(Waiting {
            pane: self.pane.clone(),
            uac: true,
            name: self.name.clone(),
            attention: attention.to_string(),
            title: title.chars().take(80).collect(),
        })
    }
}

struct Probe {
    turn: Turn,
    pending: Option<oneshot::Receiver<Sample>>,
    sampled: Instant,
    last: Sample,
}

pub(super) struct Tracker {
    jobs: SyncSender<Job>,
    probes: HashMap<String, Probe>,
}

impl Tracker {
    pub(super) fn new() -> Self {
        let (jobs, work) = mpsc::sync_channel::<Job>(32);
        // No screen I/O on the relay thread. A full queue defers another
        // read until the next metadata tick. Dropping the tracker stops it.
        if let Err(e) = std::thread::Builder::new()
            .name("uac-waiting".into())
            .spawn(move || {
                for job in work {
                    if job.reply.is_closed() {
                        continue;
                    }
                    let sample = job.classify(screen(&job.pane).as_deref());
                    let _ = job.reply.send(sample);
                }
            })
        {
            super::log(&format!("UAC screen worker: {e}"))
        }
        Self {
            jobs,
            probes: HashMap::new(),
        }
    }

    pub(super) fn collect(
        &mut self,
        layout: &Layout,
        claims: &[(String, String, i64)],
        children: &HashMap<String, String>,
        waiting: &mut Vec<Waiting>,
    ) {
        self.update(layout, claims, children, waiting, |pane, name| {
            state::known_mode_of(None, pane, name)
        });
    }

    fn update(
        &mut self,
        layout: &Layout,
        claims: &[(String, String, i64)],
        children: &HashMap<String, String>,
        waiting: &mut Vec<Waiting>,
        mode: impl Fn(&str, &str) -> Option<Mode>,
    ) {
        let mut previous = std::mem::take(&mut self.probes);
        for (project, pane, claimed) in claims {
            // The local live layout has already applied the primary claim
            // last for a group. Never double-count the group's other keys
            // or a child already covered by sentinel supervision.
            if children.contains_key(pane) || self.probes.contains_key(pane) {
                continue;
            }
            let Some(row) = layout
                .pane(pane)
                .filter(|p| p["project"] == project.as_str())
            else {
                continue;
            };
            let status = row["agent_status"].as_str().unwrap_or_default();
            if !matches!(status, "blocked" | "unknown" | "idle" | "done") {
                continue;
            }
            let name = row["name"].as_str().unwrap_or_default();
            let harness = row["agent"].as_str().unwrap_or_default();
            if harness.is_empty()
                || mode(pane, name)
                    .or_else(|| row["labels"]["vega.mode"].as_str().and_then(Mode::parse))
                    == Some(Mode::Headless)
            {
                continue;
            }
            let turn = Turn {
                project: project.clone(),
                claimed: *claimed,
                name: name.into(),
                harness: harness.into(),
                status: status.into(),
                completed: row["completion_seq"].as_u64().unwrap_or(0),
            };
            let mut probe = previous
                .remove(pane)
                .filter(|p| p.turn == turn)
                .unwrap_or(Probe {
                    turn,
                    pending: None,
                    last: Sample::Retry,
                    sampled: Instant::now(),
                });
            if let Some(mut rx) = probe.pending.take() {
                match rx.try_recv() {
                    Ok(sample) => {
                        probe.sampled = Instant::now();
                        probe.last = sample;
                    }
                    Err(TryRecvError::Empty) => probe.pending = Some(rx),
                    Err(TryRecvError::Closed) => probe.last = Sample::Retry,
                }
            }
            if let Sample::Hand(hand) = &probe.last {
                waiting.push(hand.clone());
            }
            // A read right after completion can catch the previous prompt
            // before a redraw. Recheck a quiet result after a minute.
            // Refresh dialogs, open hands, partial redraws and missing
            // counters on the next metadata tick.
            if probe.pending.is_none()
                && (!matches!(probe.last, Sample::Quiet)
                    || matches!(status, "blocked" | "unknown")
                    || probe.turn.completed == 0
                    || probe.sampled.elapsed() >= Duration::from_secs(60))
            {
                let (reply, rx) = oneshot::channel();
                let name = if name.is_empty() { "UAC" } else { name };
                if self
                    .jobs
                    .try_send(Job {
                        pane: pane.clone(),
                        name: name.into(),
                        status: status.into(),
                        reply,
                    })
                    .is_ok()
                {
                    probe.pending = Some(rx);
                }
            }
            self.probes.insert(pane.clone(), probe);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc::Receiver;
    type Claims = Vec<(String, String, i64)>;

    fn fixture() -> (Tracker, Receiver<Job>, Layout, Claims) {
        let (jobs, rx) = mpsc::sync_channel(4);
        let claims = vec![
            ("org/lib".into(), "t2".into(), 1),
            ("org/main".into(), "t2".into(), 1),
        ];
        let layout=Layout{panes:vec![
            json!({"pane_id":"t2","name":"lead","labels":{"vega.role":"uac"},"agent":"codex","agent_status":"idle","completion_seq":7}),
            json!({"pane_id":"t4","name":"released","labels":{"vega.role":"uac"},"agent":"codex","agent_status":"idle","completion_seq":7}),
        ]}.apply_claims(&claims);
        (
            Tracker {
                jobs,
                probes: HashMap::new(),
            },
            rx,
            layout,
            claims,
        )
    }
    fn tick(
        tracker: &mut Tracker,
        layout: &Layout,
        claims: &[(String, String, i64)],
    ) -> Vec<Waiting> {
        let mut hands = Vec::new();
        tracker.update(layout, claims, &HashMap::new(), &mut hands, |_, _| None);
        hands
    }
    fn respond(jobs: &Receiver<Job>, screen: Option<&str>) {
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.pane, "t2");
        let sample = job.classify(screen);
        job.reply.send(sample).unwrap();
    }
    #[test]
    fn headed_question_counts_once_for_the_primary_project_and_clears_on_work() {
        let (mut tracker, jobs, mut layout, claims) = fixture();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, Some("• Which one?\n\n› "));
        let hands = tick(&mut tracker, &layout, &claims);
        assert_eq!(hands.len(), 1);
        assert_eq!(hands[0].name, "lead");
        assert_eq!(hands[0].attention, "asking");
        assert_eq!(hands[0].title, "asks: Which one?");
        assert!(layout.in_project("org/main", "t2"));
        assert!(!layout.in_project("org/lib", "t2"));
        assert_eq!(tick(&mut tracker, &layout, &claims), hands);
        let late = jobs.try_recv().unwrap();
        layout.panes[0]["agent_status"] = "working".into();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        assert!(late.reply.is_closed());
        layout.panes[0]["agent_status"] = "done".into();
        layout.panes[0]["completion_seq"] = 8.into();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, Some("• Done.\n› "));
        assert!(
            tick(&mut tracker, &layout, &claims).is_empty(),
            "no UAC silence"
        );
        assert!(jobs.try_recv().is_err(), "a quiet completed turn is cached");
        // The last screen draw can arrive after the status change.
        tracker.probes.get_mut("t2").unwrap().sampled -= Duration::from_secs(61);
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, Some("• Choose one?\n› "));
        assert_eq!(tick(&mut tracker, &layout, &claims)[0].attention, "asking");
        respond(&jobs, Some("• Done.\n› "));
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
    }
    #[test]
    fn dialogs_refresh_without_a_new_turn_and_late_reads_cannot_restore_a_hand() {
        let (mut tracker, jobs, mut layout, claims) = fixture();
        layout.panes[0]["agent_status"] = "blocked".into();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, Some("Do you want to proceed?\n❯ 1. Yes"));
        assert_eq!(tick(&mut tracker, &layout, &claims)[0].attention, "input");
        respond(
            &jobs,
            Some("Question 1/1\nWhich format?\n❯ 1. Text\n2. JSON"),
        );
        assert_eq!(tick(&mut tracker, &layout, &claims)[0].attention, "asking");
        let late = jobs.try_recv().unwrap();
        assert!(tick(&mut tracker, &layout, &[]).is_empty());
        assert!(late.reply.send(Sample::Retry).is_err());
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, None);
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        respond(&jobs, Some("Trust this folder?"));
        layout.panes.clear();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
    }
    #[test]
    fn skips_headless_and_supervised_children_and_retries_partial_redraw() {
        let (mut tracker, jobs, mut layout, claims) = fixture();
        let mut hands = vec![];
        tracker.update(
            &layout,
            &claims,
            &HashMap::from([("t2".into(), "lead".into())]),
            &mut hands,
            |_, _| Some(Mode::Headed),
        );
        tracker.update(&layout, &claims, &HashMap::new(), &mut hands, |_, _| {
            Some(Mode::Headless)
        });
        layout.panes[0]["labels"]["vega.mode"] = "headless".into();
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
        assert!(jobs.try_recv().is_err());
        // A later explicit mode record overrides the original launch label.
        for screen in [Some("still drawing"), Some("• Proceed?\n› ")] {
            tracker.update(&layout, &claims, &HashMap::new(), &mut hands, |_, _| {
                Some(Mode::Headed)
            });
            assert!(hands.is_empty());
            respond(&jobs, screen);
        }
        tracker.update(&layout, &claims, &HashMap::new(), &mut hands, |_, _| {
            Some(Mode::Headed)
        });
        assert_eq!(hands[0].attention, "asking");
        assert!(tick(&mut tracker, &layout, &claims).is_empty());
    }
}
