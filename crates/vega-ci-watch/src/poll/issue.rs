//! Issue discovery, run sub-targets and per-pane verdict mail.

use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{iso, Got, PollError, Req};
use crate::gh::escape;
use crate::store::State;
use crate::{Bucket, Check, Target};
use std::collections::{BTreeMap, BTreeSet};

const NOT_ROUTED_AFTER: i64 = 10 * 60;
const MAX_PAGES: usize = 5;
const AGENT_STATUS: &str = "<!-- fullsend:agent-status:";
const TERMINAL: &str = "<!-- fullsend:status:terminal -->";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Issue {
    info: Info,
    lists: BTreeMap<String, Page<ListRun>>,
    comments: BTreeMap<String, Page<AgentStatus>>,
    active: BTreeMap<u64, Run>,
    retired: BTreeSet<u64>,
    completed: Vec<Completed>,
    not_routed: BTreeMap<String, BTreeMap<u64, i64>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
struct Info {
    title: String,
    state: String,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default, skip_serializing)]
    pull_request: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct ListRun {
    id: u64,
    display_title: String,
    created_at: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct AgentStatus {
    id: u64,
    outcome: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
struct Run {
    info: Option<RunInfo>,
    jobs: BTreeMap<String, Page<Job>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct RunInfo {
    name: String,
    event: String,
    status: String,
    conclusion: Option<String>,
    created_at: String,
    html_url: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Job {
    name: String,
    status: String,
    conclusion: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Completed {
    id: u64,
    info: RunInfo,
    jobs: Vec<Job>,
    #[serde(default)]
    jobs_truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Page<T> {
    items: Vec<T>,
    next: bool,
}

impl Issue {
    pub(crate) fn details(&self) -> (&str, &str) {
        (&self.info.title, &self.info.state)
    }

    pub(crate) fn truncated(&self) -> impl Iterator<Item = &str> {
        truncated(&self.lists)
            .chain(truncated(&self.comments))
            .chain(self.active.values().flat_map(|run| truncated(&run.jobs)))
    }

    pub(crate) fn checks(&self) -> impl Iterator<Item = Check> + '_ {
        self.active.iter().map(|(id, run)| Check {
            name: run.info.as_ref().map_or_else(
                || format!("run {id}"),
                |info| format!("{} run {id}", info.name),
            ),
            bucket: Bucket::Pending,
            note: None,
        })
    }

    pub(crate) fn waiting(&self, pane: &str) -> bool {
        !self.active.is_empty() || self.not_routed.contains_key(pane)
    }

    pub(crate) fn has_seen_runs(&self) -> bool {
        !self.retired.is_empty()
    }

    fn statuses(&self) -> impl Iterator<Item = &AgentStatus> {
        self.comments.values().flat_map(|page| &page.items)
    }
}

fn decode<T: DeserializeOwned>(body: &str, endpoint: &str) -> Result<T, PollError> {
    serde_json::from_str(body).map_err(|e| PollError::Other(format!("{endpoint}: {e}")))
}

fn status(endpoint: &str, code: u16) -> PollError {
    PollError::Other(format!("{endpoint}: HTTP {code}"))
}

/// Keep the projection of each page alongside its ETag, including whether
/// there was another page. A 304 must still participate in title matching.
fn pages<T>(
    req: &mut Req,
    base: &str,
    old: &BTreeMap<String, Page<T>>,
    parse: impl Fn(&str) -> Result<Vec<T>, PollError>,
) -> Result<BTreeMap<String, Page<T>>, PollError>
where
    T: Clone,
{
    let mut result = BTreeMap::new();
    for number in 1..=MAX_PAGES {
        let path = if number == 1 {
            base.to_string()
        } else {
            format!("{base}&page={number}")
        };
        let page = match req.get(path.clone())? {
            Got::Fresh(r) => Page {
                items: parse(&r.body)?,
                next: r.has_next_page,
            },
            Got::Same => old.get(&path).cloned().ok_or_else(|| {
                PollError::Other(format!("{base}: conditional response without cached page"))
            })?,
            Got::Status(code) => return Err(status(base, code)),
        };
        let next = page.next;
        result.insert(path, page);
        if !next {
            break;
        }
    }
    Ok(result)
}

/// Cached even after a 304. Report the capped endpoint without the page number.
fn truncated<T>(pages: &BTreeMap<String, Page<T>>) -> impl Iterator<Item = &str> {
    let last_page = format!("&page={MAX_PAGES}");
    pages
        .iter()
        .filter_map(move |(path, page)| page.next.then(|| path.strip_suffix(&last_page)).flatten())
}

fn agent_statuses(body: &str) -> Result<Vec<AgentStatus>, PollError> {
    #[derive(Deserialize)]
    struct Comment {
        body: String,
    }
    let comments: Vec<Comment> = decode(body, "issue comments")?;
    Ok(comments
        .iter()
        .filter_map(|comment| {
            let body = &comment.body;
            let (_, marker) = body.split_once(AGENT_STATUS)?;
            let id = marker.split_once("-->")?.0.trim().parse().ok()?;
            let outcome = body
                .split_once(TERMINAL)
                .and_then(|(_, after)| after.lines().map(str::trim).find(|line| !line.is_empty()));
            Some(AgentStatus {
                id,
                outcome: outcome.map(String::from),
            })
        })
        .collect())
}

pub(super) fn poll(
    s: &mut State,
    t: &Target,
    number: u64,
    now: i64,
    mut req: Req,
) -> Result<bool, PollError> {
    let repo = format!("repos/{}", t.repo);
    let issue_path = format!("{repo}/issues/{number}");
    let info: Info = match req.get(issue_path.clone())? {
        Got::Fresh(r) => decode(&r.body, "issue")?,
        Got::Same => s
            .issue
            .as_ref()
            .map(|issue| issue.info.clone())
            .ok_or_else(|| PollError::Other("issue: conditional response without cache".into()))?,
        Got::Status(404) if s.issue.is_none() => {
            s.ended = Some("not found".into());
            return Ok(true);
        }
        Got::Status(code) => return Err(status("issue", code)),
    };
    if info.pull_request.is_some() {
        s.ended = Some("is a pull request".into());
        return Ok(true);
    }

    let issue = s.issue.get_or_insert_with(Issue::default);
    let mut changed = issue.info != info;
    issue.info = info;
    // The issue response is safe to commit even if discovery later fails.
    if let Some(tag) = req.used.get(&issue_path) {
        s.etags.insert(issue_path.clone(), tag.clone());
    } else {
        s.etags.remove(&issue_path);
    }
    if issue.info.state == "closed" {
        s.ended = Some("closed".into());
        return Ok(true);
    }
    if changed {
        s.changed = now;
    }

    let start = iso(s.since);
    let mut lists = BTreeMap::new();
    for event in ["issues", "issue_comment"] {
        #[derive(Deserialize)]
        struct Runs {
            workflow_runs: Vec<ListRun>,
        }
        lists.extend(pages(
            &mut req,
            &format!(
                "{repo}/actions/runs?event={event}&created={}&per_page=100",
                escape(&format!(">={start}"))
            ),
            &issue.lists,
            |body| decode::<Runs>(body, "issue workflow runs").map(|r| r.workflow_runs),
        )?);
    }
    let comments = pages(
        &mut req,
        &format!(
            "{issue_path}/comments?since={}&per_page=100",
            escape(&start)
        ),
        &issue.comments,
        agent_statuses,
    )?;

    changed |= issue.comments != comments;
    issue.lists = lists;
    issue.comments = comments;
    let ids: BTreeSet<_> = issue
        .lists
        .values()
        .flat_map(|page| &page.items)
        .filter(|run| run.display_title == issue.info.title && run.created_at >= start)
        .map(|run| run.id)
        .chain(issue.statuses().map(|comment| comment.id))
        .filter(|id| !issue.retired.contains(id))
        .collect();
    for id in ids {
        if let std::collections::btree_map::Entry::Vacant(entry) = issue.active.entry(id) {
            entry.insert(Run::default());
            changed = true;
        }
    }

    // One broken sub-target must not suppress the other runs' verdicts.
    let mut error = None;
    issue.active.retain(|&id, run| {
        if matches!(error, Some(PollError::Limited(_))) {
            return true;
        }
        let path = format!("{repo}/actions/runs/{id}");
        let mut next = run.clone();
        match poll_run(&mut next, &path, &start, &mut req) {
            Ok(keep) => {
                changed |= !keep || *run != next;
                if keep {
                    *run = next;
                } else {
                    issue.retired.insert(id);
                    if let Some(info) = next.info.take().filter(|info| info.created_at >= start) {
                        let jobs_truncated = truncated(&next.jobs).next().is_some();
                        issue.completed.push(Completed {
                            id,
                            info,
                            jobs_truncated,
                            jobs: next
                                .jobs
                                .into_values()
                                .flat_map(|page| page.items)
                                .collect(),
                        });
                    }
                }
                keep
            }
            Err(err) => {
                let jobs = format!("{path}/jobs?");
                req.used
                    .retain(|key, _| key != &path && !key.starts_with(&jobs));
                error = Some(err);
                true
            }
        }
    });
    s.etags = req.used;
    s.polled = now;
    if changed {
        s.changed = now;
    }
    error.map_or(Ok(changed), Err)
}

/// Whether the run still needs polling. A comment can point at an older run
/// if it was edited after the watch started.
fn poll_run(run: &mut Run, path: &str, start: &str, req: &mut Req) -> Result<bool, PollError> {
    match req.get(path.to_string())? {
        Got::Fresh(r) => run.info = Some(decode(&r.body, "issue run")?),
        Got::Same => {}
        Got::Status(code) => return Err(status("issue run", code)),
    }
    let info = run
        .info
        .as_ref()
        .ok_or_else(|| PollError::Other("issue run: conditional response without cache".into()))?;
    if info.created_at.as_str() < start {
        run.info = None;
        return Ok(false);
    }
    #[derive(Deserialize)]
    struct Jobs {
        jobs: Vec<Job>,
    }
    run.jobs = pages(
        req,
        &format!("{path}/jobs?per_page=100"),
        &run.jobs,
        |body| decode::<Jobs>(body, "issue run jobs").map(|j| j.jobs),
    )?;
    Ok(info.status != "completed"
        || run
            .jobs
            .values()
            .flat_map(|page| &page.items)
            .any(|job| job.status != "completed"))
}

impl Completed {
    fn not_routed(&self) -> bool {
        if self.jobs_truncated {
            return false;
        }
        if !self.jobs.is_empty()
            && self
                .jobs
                .iter()
                .all(|job| job.conclusion.as_deref() == Some("skipped"))
        {
            return true;
        }
        self.info.conclusion.as_deref() == Some("success")
            && self.jobs.iter().all(|job| {
                let name = job.name.rsplit(" / ").next().unwrap_or(&job.name);
                let name = name.to_ascii_lowercase();
                job.conclusion.as_deref() == Some("skipped")
                    || name.contains("dispatch")
                    || name.contains("route")
            })
    }

    fn mail(&self, title: &str, outcome: Option<&str>) -> String {
        let info = &self.info;
        let conclusion = info.conclusion.as_deref().unwrap_or("unknown conclusion");
        let verdict = match Bucket::of_run(&info.status, info.conclusion.as_deref()) {
            Bucket::Pass => "green",
            Bucket::Fail => "red",
            _ => conclusion,
        };
        let jobs = if self.jobs.is_empty() {
            "none".into()
        } else {
            self.jobs
                .iter()
                .map(|job| {
                    format!(
                        "{}={}",
                        job.name,
                        job.conclusion.as_deref().unwrap_or("unknown")
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        };
        let job_label = if self.jobs_truncated {
            "Jobs (truncated)"
        } else {
            "Jobs"
        };
        let mut text = format!(
            "ci: {title} run {} ({} / {}): {verdict}. {job_label}: {jobs}\n{}",
            self.id, info.name, info.event, info.html_url
        );
        if let Some(line) = outcome {
            text.push('\n');
            text.push_str(line);
        }
        text
    }
}

pub(super) fn mails(
    issue: &mut Issue,
    title: &str,
    ended: Option<&str>,
    watchers: &[(String, i64)],
    now: i64,
) -> Vec<(String, String)> {
    let outcomes: BTreeMap<_, _> = issue
        .statuses()
        .filter_map(|comment| Some((comment.id, comment.outcome.clone()?)))
        .collect();
    let completed = std::mem::take(&mut issue.completed);
    let mut mails = Vec::new();
    issue
        .not_routed
        .retain(|pane, _| watchers.iter().any(|(p, _)| p == pane));
    for (pane, since) in watchers {
        let start = iso(*since);
        let runs = completed.iter().filter(|run| run.info.created_at >= start);
        let pending = issue.not_routed.entry(pane.clone()).or_default();
        for run in runs.clone().filter(|run| run.not_routed()) {
            pending.insert(run.id, now);
        }
        let mut verdicts = runs.filter(|run| !run.not_routed()).peekable();
        let flush = verdicts.peek().is_some()
            || ended.is_some()
            || pending.values().any(|at| now - at >= NOT_ROUTED_AFTER);
        let mut folded = (flush && !pending.is_empty()).then(|| {
            let runs = std::mem::take(pending)
                .into_keys()
                .map(|id| match outcomes.get(&id) {
                    Some(line) => format!("{id} ({line})"),
                    None => id.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("Not routed: {runs}")
        });
        for run in verdicts {
            let mut mail = run.mail(title, outcomes.get(&run.id).map(String::as_str));
            if let Some(line) = folded.take() {
                mail.push('\n');
                mail.push_str(&line);
            }
            mails.push((pane.clone(), mail));
        }
        if let Some(why) = ended {
            let mut text = format!("ci: {title} {why}; watch ended");
            if let Some(line) = folded.take() {
                text.push('\n');
                text.push_str(&line);
            }
            mails.push((pane.clone(), text));
        }
        if let Some(line) = folded {
            mails.push((pane.clone(), format!("ci: {title} — {line}")));
        }
    }
    issue.not_routed.retain(|_, pending| !pending.is_empty());
    mails
}
