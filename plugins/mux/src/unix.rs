// `vega mux`: agent messaging and lifecycle over hc terminals.
// Vega retains model selection, lineage, mail and dialog policy; hc
// owns terminal transport. Direct prompts carry the receiver's reply command.

mod backend;
mod dialog;
mod hc_spawn;
mod hook;
mod import;
mod next;
mod remote_mode;
mod remote_spawn;
mod reopen;
mod spawn_record;
mod tier;
mod transcript;
use vega_herdr::launch as trust;
use vega_herdr::launch::default_args;
mod worktree;

use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::builder::TypedValueParser;
use clap::error::ErrorKind;
use clap::{CommandFactory, Parser, Subcommand};
use serde_json::Value;
use vega_herdr::capacity;
use vega_herdr::lanes;
use vega_herdr::state::{
    children, drop_kept_brief, forget, keep_brief, kept_brief, mode_of, parent_of, relay_running,
    save_mode, save_task, saved_task, state_file, KeptBrief, Mode,
};
use vega_herdr::{
    agent_name, cell, collapse_home, machine, print_failure, set_machine, str_of, Failure,
};

#[derive(Parser)]
#[command(
    name = "vega mux",
    bin_name = "vega mux",
    disable_version_flag = true,
    about = "Agent messaging across mux terminals",
    after_help = "Examples:\n  vega mux                         # agents in this workspace\n  vega mux --all                   # all workspaces, plus panes without an agent\n  vega mux show t7             # kind, name, status, title and recent output\n  vega mux transcript t7 --last # its last reply, from its session log\n  vega mux send t7 \"ping\"       # send a message; the reply arrives as a new prompt\n  vega mux send rev \"status?\"       # target an agent by its name instead of its pane\n  vega mux spawn rev --kind codex --tier balanced  # start a codex agent in a new tab\n  vega mux close fix-login         # close a worker (its worktree workspace)"
)]
struct Cli {
    /// List agents in all workspaces, plus workspace labels and panes without an agent
    #[arg(long)]
    all: bool,
    /// Act on another saved machine (hc fleet)
    #[arg(long, global = true)]
    machine: Option<String>,
    /// Assert the declared backend; cannot change the host declaration
    #[arg(long, global = true, value_parser = ["hc", "rex"])]
    #[allow(dead_code)]
    backend: Option<String>,
    /// Print the agent guide for this plugin, SKILL.md form (read by `vega skills`)
    #[arg(long)]
    skill: bool,
    /// Print the bare version
    #[arg(short = 'V', short_alias = 'v', long)]
    version: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

const SKILL: &str = include_str!("../SKILL.md");

#[derive(Subcommand)]
// Clap owns one parsed command; keep spawn arguments together without another allocation.
#[allow(clippy::large_enum_variant)]
enum Cmd {
    /// Start a background program, optionally in a tab on its host
    #[command(after_help = include_str!("../help/run.md"))]
    Run(program::Run),
    /// End a program, retaining its finished terminal
    #[command(after_help = "Examples:\n  vega mux kill t7\n  vega mux kill io/t7")]
    Kill { target: String },

    /// Complete live terminal inventory on one host (cleanup contract)
    #[command(after_help = include_str!("../help/live.md"))]
    Live {
        #[arg(long)]
        json: bool,
    },
    /// All reachable terminals in the vega data contract
    #[command(after_help = "Examples:\n  vega mux ls --json\n  vega mux ls") ]
    Ls {
        /// Print typed terminals and the vegad snapshot stream path
        #[arg(long)]
        json: bool,
    },
    /// Persist remote spawn metadata on the pane host (internal JSON protocol)
    #[command(hide = true)]
    RecordSpawn { payload: String },
    /// Prepare repository trust using this machine's policy before a remote hc launch (JSON)
    #[command(
        hide = true,
        after_help = "Used by remote spawn; applies host-local trust.toml roots or existing repository trust.\nExample: vega mux prepare --kind codex --cwd /src/repo"
    )]
    Prepare {
        #[arg(long, hide = true)]
        require_builder: bool,
        #[arg(long, value_parser = ["claude", "codex", "pi", "agy"])]
        kind: String,
        #[arg(long)]
        cwd: String,
        #[arg(long)]
        worktree: Option<String>,
        #[arg(long, requires = "worktree")]
        base: Option<String>,
    },
    /// Agent hooks: question routing, shadow state and config installation
    #[command(hide = true)]
    Hook {
        #[command(subcommand)]
        action: HookCmd,
    },
    /// Answer only a question dialog; trust and permission stay with the Slayer
    #[command(
        after_help = "Rechecks before acting, navigates with arrows, and verifies the next screen.\nExit 2 for every other dialog kind. Text requires Claude's empty Type something.\neditor; unsupported editors are refused. Answers one question at a time; inspect\nany next question or review screen with `vega mux dialog <target>`.\n\nExamples:\n  vega mux answer t7 --option 2\n  vega mux answer rev --text Blue"
    )]
    Answer {
        /// Pane id or unique agent name
        target: String,
        /// Numbered option to select with arrow keys
        #[arg(long, required_unless_present = "text", conflicts_with = "text")]
        option: Option<usize>,
        /// Free text for the question's answer editor
        #[arg(long, required_unless_present = "option", conflicts_with = "option")]
        text: Option<String>,
    },
    /// Classify the visible dialog (exit 0 present, 1 absent)
    #[command(after_help = "Examples:\n  vega mux dialog t7\n  vega mux dialog rev --json")]
    Dialog {
        /// Pane id or unique agent name
        target: String,
        /// Print JSON including the raw screen
        #[arg(long)]
        json: bool,
    },
    /// Send a message to another agent; it arrives as a new prompt with a reply footer
    #[command(
        after_help = "hc targets: an unsent draft in the input box holds the send up to 60 s (VEGA_MUX_DRAFT_WAIT_MS), then fails with draft_pending; vega post send queues instead.\n\nhc machine names must equal registry hosts. Qualified mail (machine/t7) is checked in the registry before sending; unknown hosts fail. Diagnose with vega config infra --fleet.\n\nExamples:\n  vega mux send t7 \"ping\"\n  vega mux send reviewer \"Review done? Reply with a 1-line status.\"\n  vega mux send rev --file /tmp/review-notes.md\n  printf '%s' \"$msg\" | vega mux send rev -"
    )]
    Send {
        /// Target agent: pane id (e.g. t7) or unique agent name
        target: String,
        /// Message text; `-` reads it from stdin
        #[arg(required_unless_present = "file", conflicts_with = "file")]
        text: Option<String>,
        /// Read the message text from a file (no shell quoting needed)
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
        /// Urgent: paste it into the pane at once, even mid-turn, instead of mail
        #[arg(long)]
        now: bool,
    },
    /// Show one agent: kind, name, status, unread mail, parent, title, cwd and recent output
    #[command(after_help = "Examples:\n  vega mux show t7\n  vega mux show rev --lines 200")]
    Show {
        /// Target agent: pane id (e.g. t7) or unique agent name
        target: String,
        /// Number of recent terminal lines to read
        #[arg(long, default_value_t = 30)]
        lines: u32,
    },
    /// Read an agent's session log: prompts, replies, tool calls and errors
    #[command(
        after_help = "Reads the agent's own log, not the screen: claude ~/.claude/projects, codex\n~/.codex/sessions, pi ~/.pi/agent/sessions, agy ~/.gemini/antigravity-cli/brain.\nThe spawn record names the session; without one, the cwd's only log is used, or the error\nlists the candidates for --session. Replies are numbered: pass the last number\nyou saw to --since. Text is cut at 300 chars (--full); --last prints it whole.\nThis machine only.\n\nExamples:\n  vega mux transcript t7              # newest 20 entries\n  vega mux transcript rev --last          # its last reply, full text\n  vega mux transcript rev --since 12      # everything after reply 12\n  vega mux transcript rev --count"
    )]
    Transcript {
        /// Target agent: pane id (e.g. t7) or unique agent name
        target: String,
        /// Only the last assistant reply, untruncated
        #[arg(long, conflicts_with_all = ["since", "count"])]
        last: bool,
        /// Only entries after reply N (the `reply` column, or `replies:` of an earlier call)
        #[arg(long, value_name = "N", conflicts_with = "count")]
        since: Option<usize>,
        /// Only the number of replies and entries
        #[arg(long)]
        count: bool,
        /// Number of newest entries to show
        #[arg(long, value_name = "N", default_value_t = 20)]
        entries: usize,
        /// Do not truncate entry text
        #[arg(long)]
        full: bool,
        /// Session id or log path, when none is recorded and the cwd has several
        #[arg(long, value_name = "ID|PATH")]
        session: Option<String>,
    },
    /// Show or set who answers a child's questions: headless (its parent) or headed (the user)
    #[command(
        after_help = "Spawn defaults to headless (spawn --headed or --interactive: headed); adopt\ndefaults to headed (adopt --headless: headless). Headless: the ask-parent hook denies in-pane questions\n(AskUserQuestion, request_user_input, request_user_input_async) and names the\ncommand to ask the parent; a headed codex async question mails the parent a copy.\nChildren without a valid mode record stay headless for compatibility.\nHeaded asking, silent and input do not wake the parent; exited, failure,\nquota, completed and decided still do. Without a mode: print the current one.\n\nExamples:\n  vega mux mode t8 headed\n  vega mux mode fix headless\n  vega mux mode fix"
    )]
    Mode {
        /// Target agent: pane id (e.g. t7) or unique agent name
        target: String,
        /// The new mode; omit it to print the current one
        #[arg(value_enum)]
        mode: Option<ModeArg>,
        /// Print the versioned mode result as JSON
        #[arg(long, hide = true)]
        json: bool,
    },
    /// Focus the agent that has waited longest for you (done or blocked), on any host
    #[command(
        after_help = "vegad keeps the queue (docs/design/mux-next.md): an agent waits from its first\ndone or blocked until it works again, its question goes away, it closes, or\nit gets the focus. Other\nhosts' queues come from the registry; without it, this host's only.\n\nherdr-app focuses the terminal, also one on a saved machine. Nothing waiting:\n`none`, exit 0. No default vega key binding.\n\nExamples:\n  vega mux next\n  vega mux next --status blocked,done"
    )]
    Next {
        /// Which waits count, comma-separated: done, blocked
        #[arg(long, value_delimiter = ',', default_value = "done", value_parser = clap::builder::PossibleValuesParser::new(next::STATUSES))]
        status: Vec<String>,
    },
    /// List local hc spawn records whose terminals are no longer live
    #[command(after_help = "Shows pane, name, kind, parent, branch, worktree, cwd and session. A dash means not recorded.\n\nExamples:\n  vega mux closed\n  vega mux reopen t7")]
    Closed,
    /// Close an agent's terminal
    #[command(
        after_help = "Kills and removes the agent's terminal. For a spawned --worktree agent, the\nplaceholder shell of its space goes too when nothing else runs in that space.\nYour own terminal is refused. Close before `wt remove <branch>`.\nA recorded local hc spawn prints a recovery receipt. List these with `vega mux closed`.\n\nExamples:\n  vega mux close fix-login\n  vega mux close t9"
    )]
    Close {
        /// Target agent: pane id (e.g. t9) or unique agent name
        target: String,
    },
    /// Dismiss a child's waiting hand: the user handled it in the pane
    #[command(
        after_help = "Clears the child's silence and counts it as having answered its last brief, so\nturns you type into a headed child stay unflagged until its parent briefs it\nagain. Done and park records stay. Run it on the machine that holds the parent\nrecord (the parent's vegad host).\n\nExamples:\n  vega mux dismiss fable-chat\n  vega mux dismiss hc:t1w"
    )]
    Dismiss {
        /// Child: pane id (e.g. hc:t1w, t9) or its recorded agent name
        target: String,
    },
    /// Recover a local hc spawn record from a verified launch and session
    #[command(after_help = include_str!("../help/import.md"))]
    Import {
        /// Original local hc terminal ID
        target: String,
        /// Original harness
        #[arg(long, value_parser = ["claude", "codex", "pi"])]
        kind: String,
        /// Absolute launch directory on this host
        #[arg(long)]
        cwd: String,
        /// Exact local session ID from that harness
        #[arg(long)]
        session: String,
    },
    /// Resume a lost agent in its kept terminal, or respawn a closed one
    #[command(after_help = include_str!("../help/reopen.md"))]
    Reopen {
        /// Recorded pane ids or unique agent names
        #[arg(required = true)]
        targets: Vec<String>,
    },
    /// Start an agent in an hc terminal, without approval prompts
    #[command(
        after_help = include_str!("../help/spawn.md")
    )]
    Spawn {
        /// Short kebab-case agent name, also the tab label: [a-z][a-z0-9-]{0,23}, e.g. link-parsing
        #[arg(required_unless_present = "resume")]
        name: Option<String>,
        /// Agent kind: codex, claude, pi or agy
        #[arg(long, required_unless_present = "resume")]
        kind: Option<String>,
        /// Override the bead tier, or choose a tier without --bead
        #[arg(long, value_parser = clap::builder::PossibleValuesParser::new(["flagship", "balanced", "budget"]).map(String::into_boxed_str))]
        tier: Option<Box<str>>,
        /// Reasoning effort for the new session [default: medium]
        #[arg(long, value_enum)]
        effort: Option<tier::Effort>,
        /// Derive the tier from this bead (label overrides type)
        #[arg(long)]
        bead: Option<Box<str>>,
        /// UAC's reserved automatic dispatch ID; never claims or reserves here
        #[arg(long, requires = "bead")]
        dispatch: Option<String>,
        /// Reason for a tier override or flagship selection
        #[arg(long)]
        why: Option<Box<str>>,
        /// Deliver the saved brief of a spawn that stopped at a dialog, once the user answered it
        #[arg(long, value_name = "PANE", conflicts_with_all = ["name", "kind", "tier", "effort", "bead", "dispatch", "why", "cwd", "at", "prompt", "prompt_file", "worktree", "env", "no_parent", "headless", "headed", "args"])]
        resume: Option<String>,
        /// Working directory of the new agent [default: current directory]
        #[arg(long)]
        cwd: Option<String>,
        /// Where to start it: a new tab in your space; split and workspace are refused [default: tab]
        #[arg(long, value_enum, conflicts_with = "worktree")]
        at: Option<At>,
        /// First task, sent with your reply footer once the agent is ready; `-` reads stdin
        #[arg(long, conflicts_with = "prompt_file")]
        prompt: Option<String>,
        /// Read the first task from a file (no shell quoting needed)
        #[arg(long, value_name = "PATH")]
        prompt_file: Option<PathBuf>,
        /// Start in a Git worktree for this branch (created if missing), with optional UI placement
        #[arg(long, value_name = "BRANCH")]
        worktree: Option<String>,
        /// Base of a new --worktree branch, e.g. origin/main after `git fetch -q`, or main when it is ahead [default: the local default branch]
        #[arg(long, value_name = "REF", requires = "worktree")]
        base: Option<String>,
        /// Env for the agent and its tool shells, repeatable, e.g. --env VEGA_GATE_ROLE=reviewer
        #[arg(long, value_name = "K=V", value_parser = parse_env)]
        env: Vec<String>,
        /// Record no parent: the brief gets no done-report footer, and vegad and vega uac do not track the agent (one that reports by its own command, e.g. a gate reviewer)
        #[arg(long)]
        no_parent: bool,
        /// Questions go to the parent (the default); kept for older briefs
        #[arg(long, conflicts_with = "headed")]
        headless: bool,
        /// Interactive sentinel: the user answers its questions in the pane
        #[arg(long, visible_alias = "interactive")]
        headed: bool,
        /// Extra agent args, appended after the defaults
        #[arg(last = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum HookCmd {
    /// Record Claude lifecycle metadata silently (shadow mode)
    State,
    /// PreToolUse hook: deny in-pane questions of an agent with a parent
    AskParent,
    /// Moved: alias for `vega config apply hooks` (claude, codex and pi)
    Install {
        /// Ignored: `vega config apply hooks` always includes codex
        #[arg(long)]
        codex: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ModeArg {
    Headless,
    Headed,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum At {
    Tab,
    Split,
    Workspace,
}

/// Where `spawn` starts the agent.
enum Place {
    At(At),
    /// Git worktree branch. `--cwd` selects the repository.
    Worktree {
        branch: String,
        base: Option<String>,
    },
}

/// Text from an argument, `-` for stdin, or a file: agents pass long prompts
/// without fighting shell quoting. Empty text is a usage error.
fn read_text(
    arg: Option<&str>,
    file: Option<&PathBuf>,
    what: &str,
) -> Result<Option<String>, Failure> {
    let text = match (arg, file) {
        (Some("-"), _) => {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map_err(|e| {
                Failure::new(
                    "usage",
                    format!("cannot read the {what} from stdin: {e}"),
                    "pipe UTF-8 text into the command",
                )
            })?;
            s
        }
        (Some(t), _) => t.to_string(),
        (None, Some(f)) => std::fs::read_to_string(f).map_err(|e| {
            Failure::new(
                "usage",
                format!("cannot read the {what} from {}: {e}", f.display()),
                "pass a readable UTF-8 file",
            )
        })?,
        (None, None) => return Ok(None),
    };
    if text.trim().is_empty() {
        return Err(Failure::new(
            "usage",
            format!("{what} text is empty"),
            "pass non-empty text, `-` for stdin, or a file",
        ));
    }
    Ok(Some(text))
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) if matches!(e.kind(), ErrorKind::DisplayHelp) => {
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            if env::args().skip(1).any(|a| a == "live") {
                let _ = e.print();
                return ExitCode::from(2);
            }
            // clap's first paragraph is the message; the rest is usage text.
            let msg = e.to_string();
            let message = msg
                .lines()
                .take_while(|l| !l.trim().is_empty())
                .map(str::trim)
                .collect::<Vec<_>>()
                .join(" ");
            let message = message.trim_start_matches("error: ");
            print_failure(&Failure::new("usage", message, "valid usage below"));
            // Inline the relevant command's help so the agent can self-correct
            // in one turn instead of calling --help next.
            let mut cmd = Cli::command();
            cmd.build(); // propagates `vega mux` into subcommand usage lines
            let sub = env::args().nth(1).filter(|a| !a.starts_with('-'));
            let help = match sub.as_deref().and_then(|s| cmd.find_subcommand_mut(s)) {
                Some(sc) => sc.render_help(),
                None => cmd.render_help(),
            };
            print!("{help}");
            return ExitCode::from(2);
        }
    };
    set_machine(cli.machine.clone());
    if cli.version {
        println!("{}", vega_build::version_line!());
        return ExitCode::SUCCESS;
    }
    if cli.skill {
        print!("{SKILL}");
        return ExitCode::SUCCESS;
    }
    if let Some(f) = cli.cmd.as_ref().and_then(validate) {
        print_failure(&f);
        return ExitCode::from(2);
    }
    let live_command = matches!(cli.cmd, Some(Cmd::Live { .. }));
    if live_command && cli.all {
        eprintln!("unsupported_scope: live lists exactly one host; omit --all");
        return ExitCode::from(2);
    }
    let mode_json = matches!(
        cli.cmd,
        Some(Cmd::Run(program::Run { json: true, .. }) | Cmd::Ls { json: true } | Cmd::Mode { json: true, .. } | Cmd::RecordSpawn { .. } | Cmd::Prepare { .. })
    );
    // Reject an unavailable declaration before spawn preparation or UI work.
    let needs_mux = !matches!(cli.cmd, Some(Cmd::Prepare { .. } | Cmd::RecordSpawn { .. } | Cmd::Hook { .. }));
    match vega_herdr::mux::current() {
        Ok(mux) => {
            if cli.backend.as_deref().is_some_and(|expected| expected != mux.backend().to_string()) && needs_mux {
                return failure_exit(&Failure::new("mux_mismatch", "--backend disagrees with the host declaration", "run the command on the owning host with its declared backend"), live_command, mode_json);
            }
            // The caller probe can save a session. Import must validate before writing.
            if !matches!(cli.cmd, Some(Cmd::Import { .. })) {
                let _ = mux.own();
            }
        }
        Err(error) if needs_mux => return failure_exit(&error, live_command, mode_json),
        Err(_) => (),
    }
    let result = match cli.cmd {
        None => backend::home(cli.all),
        Some(Cmd::Live { json }) => vega_herdr::mux::live::print(machine(), json),
        Some(Cmd::Ls { json }) => vega_herdr::mux::inventory::print(json),
        Some(Cmd::Run(run)) => run.start(machine().map(str::to_owned)),
        Some(Cmd::Kill { target }) => backend::id(&target).and_then(|id| vega_herdr::mux::current()?.kill(&id)),
        Some(Cmd::RecordSpawn { payload }) => spawn_record::receive(&payload),
        Some(Cmd::Prepare {
            require_builder,
            kind,
            cwd,
            worktree,
            base,
        }) => {
            if machine().is_some() || !Path::new(&cwd).is_absolute() {
                Err(Failure::new(
                    "usage",
                    "prepare requires a local absolute cwd",
                    "run prepare on the target machine with --cwd /absolute/path",
                ))
            } else {
                vega_herdr::builder::local(require_builder).and_then(|builder| {
                    if builder {
                        if !require_builder || kind != "codex" {
                            return Err(vega_herdr::builder::denied());
                        }
                        vega_herdr::builder::checkout(&cwd)?;
                    }
                    let tree = worktree
                        .as_ref()
                        .map(|branch| worktree::hc_worktree(&cwd, branch, base.as_deref()))
                        .transpose()?;
                    let (cwd, how) = tree.unwrap_or((cwd, String::new()));
                    let mut result = serde_json::json!({
                        "schema": 1, "trust": trust::apply(&kind, &cwd), "cwd": cwd, "how": how,
                    });
                    if builder {
                        result["builder_uid"] = vega_herdr::builder::UID.into();
                    } else {
                        result["direnv_allowed"] = trust::direnv_allowed(&kind, &cwd, None).into();
                    }
                    println!("{result}");
                    Ok(())
                })
            }
        }
        Some(Cmd::Hook {
            action: HookCmd::AskParent,
        }) => {
            hook::ask_parent();
            Ok(())
        }
        Some(Cmd::Hook {
            action: HookCmd::State,
        }) => {
            hook::state();
            Ok(())
        }
        // Moved to `vega config apply hooks` (vega-lhc.107); codex is always included.
        Some(Cmd::Hook {
            action: HookCmd::Install { .. },
        }) => return vega_plugin::run_plugin("config", &["apply", "hooks"]),
        Some(Cmd::Send {
            target,
            text,
            file,
            now,
        }) => read_text(text.as_deref(), file.as_ref(), "message")
            .and_then(|t| send(&target, &t.expect("clap requires text or --file"), now)),
        Some(Cmd::Dialog { target, json }) => return dialog::show(&target, json),
        Some(Cmd::Answer {
            target,
            option,
            text,
        }) => dialog::answer(&target, option, text.as_deref()),
        Some(Cmd::Show { target, lines }) => show(&target, lines),
        Some(Cmd::Transcript {
            target,
            last,
            since,
            count,
            entries,
            full,
            session,
        }) => {
            let view = match (last, since, count) {
                (true, _, _) => transcript::View::Last,
                (_, Some(n), _) => transcript::View::Since(n),
                (_, _, true) => transcript::View::Count,
                _ => transcript::View::Tail(entries),
            };
            return transcript::run(&target, view, full, session.as_deref());
        }
        Some(Cmd::Close { target }) => backend::close(&target),
        Some(Cmd::Closed) => reopen::receipt::closed(),
        Some(Cmd::Dismiss { target }) => dismiss(&target),
        Some(Cmd::Import { target, kind, cwd, session }) => import::run(&target, &kind, &cwd, &session),
        Some(Cmd::Reopen { targets }) => reopen::run_all(&targets),
        Some(Cmd::Next { status }) => next::run(&status),
        Some(Cmd::Mode { target, mode, json }) => set_mode(&target, mode, json),
        Some(Cmd::Spawn {
            name,
            kind,
            tier,
            effort,
            bead,
            dispatch,
            why,
            cwd,
            at,
            prompt,
            prompt_file,
            worktree,
            base,
            env,
            no_parent,
            headed,
            headless: _,
            args,
            resume,
        }) => match resume {
            Some(pane) => hc_spawn::resume(&pane),
            None => tier::policy(
                tier.as_deref(),
                effort.unwrap_or_default(),
                bead.as_deref(),
                why.as_deref(),
                cwd.as_deref(),
            )
            .and_then(|mut policy| {
                policy.dispatch = dispatch;
                let p = read_text(prompt.as_deref(), prompt_file.as_ref(), "prompt")?;
                let p = match (&policy.bead, p) {
                    (Some(id), Some(text)) => Some(format!("{text}\n\nBead: {id}")),
                    (Some(id), None) => Some(format!("Bead: {id}")),
                    (None, p) => p,
                };
                let p = match (&policy.dispatch, p) {
                    (Some(id), Some(text)) => Some(format!("{text}\n\nDispatch: {id}\nRetain this dispatch ID and claim. On Hold, finish the current step, commit, report the SHA and wait for the UAC.")),
                    (Some(_), None) => return Err(Failure::new("usage", "dispatch launch needs a brief", "pass --prompt or --prompt-file")),
                    (None, p) => p,
                };
                let place = match worktree {
                    Some(branch) => Place::Worktree { branch, base },
                    None => Place::At(at.unwrap_or(At::Tab)),
                };
                let (name, kind) = (name.expect("clap"), kind.expect("clap"));
                spawn(
                    &name,
                    &kind,
                    cwd,
                    place,
                    p.as_deref(),
                    &env,
                    no_parent,
                    spawn_mode(headed),
                    &args,
                    &policy,
                )
            }),
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => failure_exit(&f, live_command, mode_json),
    }
}

fn failure_exit(f: &Failure, live: bool, json: bool) -> ExitCode {
    if live {
        eprintln!("{}: {}; {}", f.code, f.message, f.hint);
    } else if json {
        vega_herdr::print_failure_json(f);
    } else {
        print_failure(f);
    }
    ExitCode::from(if f.code == "usage" { 2 } else { 1 })
}

/// Usage checks clap cannot express: empty strings are valid arguments to clap
/// but never a valid target or message.
fn validate(cmd: &Cmd) -> Option<Failure> {
    let empty = |s: &str| s.trim().is_empty();
    match cmd {
        Cmd::Run(program::Run { meta, .. }) if meta.iter().any(|m| m.split_once('=').is_none_or(|(k, _)| k.is_empty())) => Some(Failure::new("usage", "metadata must be KEY=VALUE", "use --meta vega.window=console")),
        Cmd::Kill { target }
        | Cmd::Answer { target, .. }
        | Cmd::Dialog { target, .. }
        | Cmd::Send { target, .. }
        | Cmd::Show { target, .. }
        | Cmd::Transcript { target, .. }
        | Cmd::Close { target }
        | Cmd::Dismiss { target }
        | Cmd::Mode { target, .. }
            if empty(target) =>
        {
            Some(Failure::new(
                "usage",
                "target is empty",
                "run `vega mux` to list agents, then pass a pane id or agent name",
            ))
        }
        Cmd::Spawn {
            worktree: Some(b), ..
        } if empty(b) => Some(Failure::new(
            "usage",
            "--worktree branch is empty",
            "pass a branch name, e.g. --worktree fix-login",
        )),
        Cmd::Spawn {
            kind: Some(kind),
            tier: None,
            bead: None,
            args,
            no_parent: false,
            resume: None,
            cwd,
            ..
        } if tier::explicit_model(args).is_none() => Some(tier::required(kind, cwd.as_deref())),
        _ => None,
    }
}

/// `vega mux mode <target> [headless|headed]`: records the mode for the
/// agent that runs in the pane now; without a mode prints it.
fn set_mode(target: &str, mode: Option<ModeArg>, json: bool) -> Result<(), Failure> {
    if let Some(result) = remote_mode::run(target, mode)? {
        return print_mode_result(&result, json);
    }
    let a = backend::agent(target)?["result"]["agent"].clone();
    let pane = str_of(&a, "pane_id");
    // A name lookup can resolve to a qualified hc address as well.
    if let Some(result) = remote_mode::run(pane, mode)? {
        return print_mode_result(&result, json);
    }
    let (name, mode) = agent_mode(&a, mode)?;
    let parent = parent_of(pane, &name);
    let questions = match (parent, mode) {
        (None, _) => {
            "note: no parent recorded: the hook leaves its dialogs alone in either mode".into()
        }
        (Some(p), Mode::Headless) => format!(
            "questions: to its parent {} (ask-parent hook)",
            p.label(&vega_herdr::state::post_host())
        ),
        (Some(_), Mode::Headed) => "questions: stay in its pane (the user answers)".into(),
    };
    let result = serde_json::json!({
        "schema": 1, "mode": mode.as_str(),
        "output": format!("mode: {} ({pane} {})\n{questions}\n", mode.as_str(), cell(&name)),
    });
    print_mode_result(&result, json)
}

fn print_mode_result(result: &Value, json: bool) -> Result<(), Failure> {
    if json {
        println!("{result}");
    } else {
        print!("{}", result["output"].as_str().unwrap_or_default());
    }
    Ok(())
}

fn agent_mode(a: &Value, requested: Option<ModeArg>) -> Result<(String, Mode), Failure> {
    let pane = str_of(a, "pane_id");
    let name = mode_agent_name(a);
    if name == "-" {
        return Err(Failure::new(
            "agent_not_ready",
            format!("agent name is not visible yet in pane {pane}; mode unchanged"),
            &format!("answer its startup dialog in the pane, then retry `vega mux mode {pane}`"),
        ));
    }
    if let Some(m) = requested {
        let m = match m {
            ModeArg::Headless => Mode::Headless,
            ModeArg::Headed => Mode::Headed,
        };
        vega_herdr::state::save_mode_checked(machine(), pane, &name, m).map_err(|e| {
            Failure::new(
                "mode_write_failed",
                format!("cannot save mode for {pane}: {e}"),
                "check the pane host's state directory permissions and retry the mode command",
            )
        })?;
    }
    let mode = mode_of(machine(), pane, &name);
    Ok((name, mode))
}

/// The name may be missing at a startup dialog. Recover it only from a
/// matching undelivered spawn, rather than trusting a stale pane's mode.
fn mode_agent_name(agent: &Value) -> String {
    if agent["name"].as_str().is_some_and(|n| !n.is_empty()) {
        return agent_name(agent).into();
    }
    kept_brief(str_of(agent, "pane_id"))
        .filter(|record| same_agent(record, agent))
        .map_or_else(|| agent_name(agent).into(), |record| record.name)
}

/// `vega mux dismiss`: the user handled a waiting child (vega-0h4c.56).
fn dismiss(target: &str) -> Result<(), Failure> {
    let strip = |p: &str| p.strip_prefix("hc:").unwrap_or(p).to_string();
    let want = strip(target);
    let all = children();
    let hits: Vec<_> = all
        .iter()
        .filter(|c| strip(&c.pane) == want || c.name == target)
        .collect();
    let c = match hits.as_slice() {
        [c] => *c,
        [] => {
            return Err(Failure::new(
                "not_a_child",
                format!("{target} is no child recorded on this machine"),
                "run it where the parent's vegad runs; vega uac lists children",
            ))
        }
        _ => {
            return Err(Failure::new(
                "ambiguous",
                format!("{target} names {} children", hits.len()),
                "pass the pane id instead of the name",
            ))
        }
    };
    vega_herdr::state::dismiss(c.machine.as_deref(), &c.pane);
    println!("dismissed: {} ({})", c.pane, c.name);
    Ok(())
}

fn show(target: &str, lines: u32) -> Result<(), Failure> {
    let info = backend::agent(target)?;
    let a = &info["result"]["agent"];
    let pane = str_of(a, "pane_id");
    let name = mode_agent_name(a);
    let raw = backend::read(pane, lines)?;
    // If the window is full and its first row has content, older output exists.
    let truncated = raw.lines().count() >= lines as usize
        && raw.lines().next().is_some_and(|l| !l.trim().is_empty());
    let recent = strip_chrome(&raw);

    println!("pane: {pane}");
    println!("kind: {}", str_of(a, "agent"));
    println!("name: {}", cell(&name));
    println!("status: {}", str_of(a, "agent_status"));
    println!(
        "unread_mail: {}",
        vega_herdr::mail::unread(a, (vega_herdr::notes::now_ms() / 1000) as i64)
    );
    println!("mail: relay metadata; unknown does not mean empty. Check `vega post log --pane {pane}` on the owning host.");
    println!(
        "parent: {}",
        a["parent"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| parent_of(pane, &name)
                .map_or("-".into(), |p| p.label(&vega_herdr::state::post_host())))
    );
    let mode = a["mode"]
        .as_str()
        .and_then(Mode::parse)
        .or_else(|| vega_herdr::state::known_mode_of(machine(), pane, &name));
    println!("mode: {}", mode.map_or("-", |m| m.as_str()));
    let selection = vega_herdr::state::spawn_of_on(machine(), pane, &name, str_of(a, "agent"));
    println!(
        "tier: {}",
        a["tier"]
            .as_str()
            .or_else(|| selection.as_ref().and_then(|r| r.tier.as_deref()))
            .unwrap_or("-")
    );
    println!(
        "model: {}",
        cell(
            a["model"]
                .as_str()
                .or_else(|| selection.as_ref().and_then(|r| r.model.as_deref()))
                .unwrap_or("-")
        )
    );
    println!(
        "effort: {}",
        cell(
            a["effort"]
                .as_str()
                .or_else(|| selection.as_ref().and_then(|r| r.effort.as_deref()))
                .unwrap_or("-")
        )
    );
    println!(
        "tier_why: {}",
        cell(
            a["tier_why"]
                .as_str()
                .or_else(|| selection.as_ref().and_then(|r| r.tier_why.as_deref()))
                .unwrap_or("-")
        )
    );
    println!(
        "bead: {}",
        cell(
            a["bead"]
                .as_str()
                .or_else(|| selection.as_ref().and_then(|r| r.bead.as_deref()))
                .unwrap_or("-")
        )
    );
    println!("cwd: {}", cell(&collapse_home(str_of(a, "cwd"))));
    println!(
        "title: {}",
        cell(&title_of(a, saved_task(str_of(a, "pane_id")).as_deref()))
    );
    if recent.is_empty() {
        println!("recent: 0 lines");
    } else {
        println!("recent[{}]:", recent.len());
        for l in &recent {
            println!("  {l}");
        }
    }
    if truncated {
        println!(
            "help: older output exists; run `vega mux show {pane} --lines {}`",
            lines * 4
        );
    }
    Ok(())
}

/// TOON header and rows for `vega mux`. The `name` column is dropped when no
/// agent has one: most agents are started by hand, and an all-`-` column
/// costs tokens per row without telling anything. `kind` always stays.
fn agent_table(agents: &[&Value]) -> Vec<String> {
    let names = agents.iter().any(|a| agent_name(a) != "-");
    let fields = if names {
        "pane,kind,name,status,cwd,title"
    } else {
        "pane,kind,status,cwd,title"
    };
    let mut out = vec![format!("agents[{}]{{{fields}}}:", agents.len())];
    for a in agents {
        let name = if names {
            format!("{},", cell(agent_name(a)))
        } else {
            String::new()
        };
        out.push(format!(
            "  {},{},{name}{},{},{}",
            str_of(a, "pane_id"),
            cell(str_of(a, "agent")),
            str_of(a, "agent_status"),
            cell(&collapse_home(str_of(a, "cwd"))),
            cell(&shorten(
                &title_of(a, saved_task(str_of(a, "pane_id")).as_deref()),
                60
            )),
        ));
    }
    out
}

/// What the agent works on. Claude Code keeps a summary in its terminal
/// title; Codex and pi only show their directory there, so fall back to the
/// task `spawn --prompt` saved for the pane (`saved_task`).
fn title_of(a: &Value, task: Option<&str>) -> String {
    let title = clean_title(str_of(a, "terminal_title_stripped"), str_of(a, "cwd"));
    match task.map(str::trim) {
        Some(l)
            if title == "-"
                && !l.is_empty()
                && !l.chars().all(|c| c.is_ascii_digit())
                && l != agent_name(a) =>
        {
            l.to_string()
        }
        _ => title,
    }
}

/// The task's first line, saved by `spawn --prompt` as the title fallback.
fn task_label(prompt: &str) -> Option<String> {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(shorten(line, 60))
}

/// How many trailing non-blank lines can belong to an agent's input UI.
const CHROME_TAIL: usize = 10;

/// Drops blank lines and the agent's input UI at the bottom of the screen:
/// everything from the first separator rule or input prompt in the last
/// lines. Covers Claude Code (`─` rule, `❯` prompt, status bar), Codex
/// (`›` prompt or popup options, status line) and pi (`─` box, cwd and cost
/// lines).
fn strip_chrome(raw: &str) -> Vec<String> {
    let mut lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail_start = lines.len().saturating_sub(CHROME_TAIL);
    if let Some(offset) = lines[tail_start..].iter().position(|l| is_chrome_start(l)) {
        lines.truncate(tail_start + offset);
    }
    lines.iter().map(|l| l.trim_end().to_string()).collect()
}

fn is_chrome_start(line: &str) -> bool {
    let t = line.trim();
    let rule = t.chars().count() >= 8 && t.chars().all(|c| c == '─');
    rule || t.starts_with('❯') || t.starts_with('›')
}

/// Terminal titles from Codex and pi only name the program or directory.
/// Strip their prefixes and show `-` when nothing about the task is left.
fn clean_title(title: &str, cwd: &str) -> String {
    // Codex appends a braille spinner while it works: `vega ⠹`.
    let mut t = title
        .trim_end_matches(|c: char| c.is_whitespace() || ('\u{2800}'..='\u{28FF}').contains(&c))
        .trim();
    for prefix in ["[ ! ] Action Required | ", "π - "] {
        t = t.strip_prefix(prefix).unwrap_or(t);
    }
    let dir = cwd.rsplit('/').next().unwrap_or("");
    if t.is_empty() || t == dir {
        "-".into()
    } else {
        t.to_string()
    }
}

fn shorten(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max - 1).collect();
        format!("{head}…")
    }
}

/// Mail through vega post when vegad delivers it (local relay running, or
/// another machine): the target gets one pointer when it is free, and the
/// reply command once per inbox batch. `--now`, no relay here, or a relay in
/// local mode (no broker): a direct paste with a one-line footer.
fn send(target: &str, text: &str, now: bool) -> Result<(), Failure> {
    let relay = relay_running() && !vega_herdr::state::relay_local();
    let remote =
        machine().is_some() || vega_herdr::pane::parse(target).is_some_and(|p| p.machine.is_some());
    if !now && (remote || relay) {
        match send_post(target, text) {
            Ok(pane) => {
                vega_herdr::history::emit(
                    "mux.send",
                    serde_json::json!({"target":pane,"target_host":machine(),"body":text,"transport":"post","cwd":env::current_dir().ok()}),
                );
                println!("sent: {target} ({pane}) as mail; it gets a pointer when it is free (from its parent: also while it works)");
                println!("help: the reply arrives as your own pointer; do not poll; --now pastes at once");
                return Ok(());
            }
            // The broker is away: the paste still works on this machine.
            Err(f) if f.code == "broker_unreachable" && !remote => {
                println!("note: broker unreachable, pasting directly");
            }
            Err(f) => return Err(f),
        }
    }
    backend::send(target, text, Footer::Peer)?;
    vega_herdr::history::emit(
        "mux.send",
        serde_json::json!({"target":target,"target_host":machine(),"body":text,"transport":"hc","cwd":env::current_dir().ok()}),
    );
    println!("sent: {target} (pasted)");
    println!("help: the reply arrives as a new prompt in this session; do not poll");
    Ok(())
}

/// `vega post send` to the target's pane; returns the pane id.
fn send_post(target: &str, text: &str) -> Result<String, Failure> {
    let a = backend::agent(target)?["result"]["agent"].clone();
    let pane = str_of(&a, "pane_id").to_string();
    let mut args = vec!["post".to_string(), "send".into()];
    // Post validates the hc machine-name/registry-host convention before enqueueing.
    // Preserve the qualified address so that check cannot be bypassed.
    args.push(pane.clone());
    args.push(text.to_string());
    let out = Command::new("vega")
        .args(&args)
        .output()
        .map_err(|e| Failure::new("vega_not_found", e.to_string(), "install vega"))?;
    if out.status.success() {
        return Ok(pane);
    }
    // vega post prints `error{code,message,hint}:` then one row.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let row = stdout.lines().nth(1).unwrap_or("").trim().to_string();
    let code = row.split(',').next().unwrap_or("post_failed").to_string();
    Err(Failure::new(
        &code,
        row,
        "see `vega post`; --now pastes directly",
    ))
}

/// The BEADS_ACTOR a local agent in `cwd` gets: `<host>/<worktree dir>`, the
/// value the dotfiles bd shim derives, so a lane's beads carry its actor on a
/// host without the shim too. None outside a git repo (the shim would derive
/// per call there) and on another machine (the actor is that host's).
fn beads_actor(cwd: &str) -> Option<String> {
    if machine().is_some() {
        return None;
    }
    lanes::actor(Path::new(cwd))
}

fn actor_env(actor: &str) -> String {
    format!("BEADS_ACTOR={actor}")
}

/// `--env K=V`: a shell variable name, then any value (empty too).
fn parse_env(s: &str) -> Result<String, String> {
    let (k, _) = s
        .split_once('=')
        .ok_or_else(|| format!("{s} is not K=V, e.g. VEGA_GATE_ROLE=reviewer"))?;
    let mut chars = k.chars();
    let valid = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        return Err(format!(
            "{k} is not a variable name: [A-Za-z_][A-Za-z0-9_]*"
        ));
    }
    Ok(s.to_string())
}

/// The terminal env of a spawned agent: lane actor, caller socket and colour defaults,
/// then `--env`, whose explicit values win. hc launches from its server env,
/// so the caller's SSH agent socket must be forwarded explicitly. claude,
/// codex (`--no-daemon`) and pi pass it on to their tool shells.
fn spawn_env(
    kind: &str,
    actor: Option<&str>,
    socket: Option<&str>,
    user: &[String],
) -> Vec<String> {
    let own = user.iter().any(|e| e.starts_with("BEADS_ACTOR="));
    let color = (kind == "codex" && !user.iter().any(|e| e.starts_with("FORCE_COLOR=")))
        .then(|| "FORCE_COLOR=1".to_string());
    // Claude's dim prompt suggestion reads as a draft in plain hc screens and
    // holds every pointer 60 s (vega-lhc.257); spawned agents go without it.
    let suggest = (kind == "claude" && !user.iter().any(|e| e.starts_with(NO_SUGGESTION_KEY)))
        .then(|| format!("{NO_SUGGESTION_KEY}false"));
    // Unattended git over ssh fails fast instead of waiting on an invisible
    // passphrase prompt (a locked macOS keychain on puck, vega-oiwq).
    let batch = (!user.iter().any(|e| e.starts_with(BATCH_SSH_KEY)))
        .then(|| format!("{BATCH_SSH_KEY}ssh -o BatchMode=yes"));
    let socket = socket
        .filter(|_| !user.iter().any(|e| e.starts_with("SSH_AUTH_SOCK=")))
        .map(|socket| format!("SSH_AUTH_SOCK={socket}"));
    actor
        .filter(|_| !own)
        .map(actor_env)
        .into_iter()
        .chain(socket)
        .chain(color)
        .chain(suggest)
        .chain(batch)
        .chain(user.iter().cloned())
        .collect()
}

const BATCH_SSH_KEY: &str = "GIT_SSH_COMMAND=";

const NO_SUGGESTION_KEY: &str = "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=";

/// Codex filters the pane env again for tool shells (`inherit = "core"`
/// drops all but a few). Set just the keys vega needs there, each `(name,
/// caller value)`, preserving the project's other policy fields: the SSH agent
/// socket. Explicit env beats the caller; extra CLI overrides come last so Codex gives them precedence.
fn spawn_args(
    kind: &str,
    keep: &[(&str, Option<&str>)],
    user: &[String],
    extra: &[String],
) -> Vec<String> {
    let mut args: Vec<String> = default_args(kind).iter().map(|s| (*s).into()).collect();
    if kind == "codex" {
        for (name, caller) in keep {
            let prefix = format!("{name}=");
            let value = user
                .iter()
                .rev()
                .find_map(|e| e.strip_prefix(&prefix))
                .or(*caller);
            if let Some(value) = value {
                // JSON quoting plus escaping DEL gives a TOML basic string too.
                let value = serde_json::to_string(value)
                    .expect("env string serializes")
                    .replace('\u{7f}', "\\u007f");
                args.extend([
                    "-c".into(),
                    format!("shell_environment_policy.set.{name}={value}"),
                ]);
            }
        }
    }
    args.extend_from_slice(extra);
    args
}

/// Spawned agents run below vegad (nice 0), so the relay keeps its pace on
/// a loaded host: the agent gets nice AGENT_NICE and its tools inherit it.
/// Not macOS `taskpolicy -b`: it confines builds to the efficiency cores.
/// Best effort, local terminals only.
const AGENT_NICE: &str = "10";

/// Spawned agents are sentinels: headless unless asked for an interactive one.
fn spawn_mode(headed: bool) -> Mode {
    if headed {
        Mode::Headed
    } else {
        Mode::Headless
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn(
    name: &str,
    kind: &str,
    cwd: Option<String>,
    place: Place,
    prompt: Option<&str>,
    user_env: &[String],
    no_parent: bool,
    mode: Mode,
    extra: &[String],
    policy: &tier::Policy,
) -> Result<(), Failure> {
    hc_spawn::spawn(
        name,
        kind,
        cwd,
        place,
        prompt,
        user_env,
        no_parent,
        mode,
        extra,
        policy.tier.as_deref(),
        Some(policy),
        None,
    )
    .map(|_| ())
}

/// Whether `agent` (the terminal's agent record) still runs the spawn `record` was
/// kept for. The agent name can be missing while it sits at a startup screen
/// (codex's update prompt); then its kind and cwd must match.
fn same_agent(record: &KeptBrief, agent: &Value) -> bool {
    match agent["name"].as_str().filter(|n| !n.is_empty()) {
        Some(n) => n == record.name,
        None => {
            !record.kind.is_empty()
                && str_of(agent, "agent") == record.kind
                && same_dir(str_of(agent, "cwd"), &record.cwd)
        }
    }
}

/// Paths equal after resolving symlinks (macOS reports /private/tmp for
/// /tmp on macOS); unresolvable ones (remote machines) compare as text.
fn same_dir(a: &str, b: &str) -> bool {
    let real = |p: &str| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
    !a.is_empty() && real(a) == real(b)
}

/// Replaces a leading `~` with `home`.
fn expand_home(path: &str, home: &str) -> String {
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{home}{rest}"),
        _ => path.to_string(),
    }
}

use spawn_record::valid_agent_name;

/// The last line of the reply footer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Footer {
    /// `send`: a peer replies only if it adds something, so agents do not loop.
    Peer,
    /// `spawn --prompt`: the spawner waits for the child's result.
    Task(Mode),
    /// `spawn --no-parent`: the origin line only; the agent reports by its
    /// own command.
    Plain,
}

/// Mail replies from another machine must use this machine's broker identity.
fn reply_origin(pane: &str, remote: bool) -> (String, String, Option<String>) {
    if remote {
        let host = vega_herdr::state::post_host();
        (
            format!("{pane} on {host}"),
            format!("vega post send --host {host} {pane}"),
            Some(host),
        )
    } else {
        (pane.into(), format!("vega mux send {pane}"), None)
    }
}

/// What a spawn's brief carries and whether the spawner becomes the agent's
/// parent (parent record, UAC lane): with `--no-parent`, neither the
/// done-report footer nor a parent.
fn handoff(no_parent: bool, mode: Mode) -> (Footer, bool) {
    if no_parent {
        (Footer::Plain, false)
    } else {
        (Footer::Task(mode), true)
    }
}

/// The footer after the origin line. `host`: this machine's name when the
/// target runs on another one.
fn footer_text(
    footer: Footer,
    me: &str,
    reply_cmd: &str,
    host: Option<&str>,
    quarantined: bool,
) -> String {
    match footer {
        Footer::Peer if quarantined => format!(" · reply only if it adds something: {reply_cmd} \"<reply>\" (your host is inbox-only: the reply is a quarantine note unless the receiver has a live operator pair grant for peer inbox mail)"),
        Footer::Peer => format!(" · reply only if it adds something: {reply_cmd} \"<reply>\""),
        Footer::Plain => String::new(),
        Footer::Task(_) if quarantined => {
            let host = format!(" --host {}", host.unwrap_or_default());
            // A receiver pair grant permits peer mail only; questions still go to the human.
            let questions = task_questions(Mode::Headed, me, &host);
            format!(
                "\nYour host is inbox-only: your mail is a quarantine note unless the receiver has a live operator pair grant for peer inbox mail.\nWhen done, run once: vega post done --to {me}{host} --outcome succeeded|failed \"<one-line result>\" (peer mail with a live pair grant; otherwise the human reads it).\n{questions}\nQuiet reporting: mail the parent only for done, blocked, or a CI verdict the parent asked for. No acknowledgement or progress mail.\nFollow-ups: a bead only for work this task cannot do, always --deps discovered-from:<your bead>; without beads, name it in your report."
            )
        }
        // The parent's relay records the outcome and wakes the parent.
        Footer::Task(mode) => {
            let host = host.map(|h| format!(" --host {h}")).unwrap_or_default();
            let questions = task_questions(mode, me, &host);
            format!(
                "\nWhen done, run once: vega post done --to {me}{host} --outcome succeeded|failed \"<one-line result>\"\nThat is your final report; do not also reply. {questions}\nQuiet reporting: mail the parent only for done, blocked, or a CI verdict the parent asked for. No acknowledgement or progress mail.\nFollow-ups: a bead only for work this task cannot do, always --deps discovered-from:<your bead>; without beads, name it in your report.\nCI: never poll gh in a loop; vega ci watch <pr|branch> mails you the verdict."
            )
        }
    }
}

fn task_questions(mode: Mode, me: &str, host: &str) -> String {
    match mode {
        Mode::Headed => "Questions, decisions or blocked: ask the user in your pane.".into(),
        Mode::Headless => format!("Questions, decisions or blocked: ask me, never the user in your pane: vega post send{host} {me} \"<question>\", then wait for my answer."),
    }
}

#[cfg(test)]
mod tests {
    /// spawn_env without the batch ssh default every spawn gets.
    fn env_of(
        kind: &str,
        actor: Option<&str>,
        socket: Option<&str>,
        user: &[String],
    ) -> Vec<String> {
        let mut env = spawn_env(kind, actor, socket, user);
        env.retain(|e| e != "GIT_SSH_COMMAND=ssh -o BatchMode=yes");
        env
    }

    #[test]
    fn pinned_host_names_remote_reply_origin() {
        const TEST: &str = "VEGA_REPLY_ORIGIN_TEST";
        if std::env::var_os(TEST).is_none() {
            let home = tempfile::tempdir().unwrap();
            let state = home.path().join(".local/state/vega");
            std::fs::create_dir_all(&state).unwrap();
            std::fs::write(
                state.join("vegad.env"),
                "VEGA_POST_HOST=mux-reply-fixture\n",
            )
            .unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::pinned_host_names_remote_reply_origin",
                    "--nocapture",
                ])
                .env(TEST, "1")
                .env("HOME", home.path())
                .env_remove("XDG_STATE_HOME")
                .env_remove("VEGA_POST_HOST")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        assert_eq!(
            super::reply_origin("w1:p1", true),
            (
                "w1:p1 on mux-reply-fixture".into(),
                "vega post send --host mux-reply-fixture w1:p1".into(),
                Some("mux-reply-fixture".into()),
            )
        );
        assert_eq!(
            super::reply_origin("w1:p1", false),
            ("w1:p1".into(), "vega mux send w1:p1".into(), None)
        );
    }
    use super::*;

    #[test]
    fn spawn_env_parses_and_orders_variables() {
        assert_eq!(
            parse_env("VEGA_GATE_ROLE=reviewer").unwrap(),
            "VEGA_GATE_ROLE=reviewer"
        );
        assert_eq!(parse_env("_X=a=b c").unwrap(), "_X=a=b c");
        assert_eq!(parse_env("EMPTY=").unwrap(), "EMPTY=");
        for bad in ["NOEQ", "=v", "1A=v", "A-B=v", "A B=v"] {
            assert!(parse_env(bad).is_err(), "{bad}");
        }
        let user = ["VEGA_GATE_ROLE=reviewer".to_string(), "FOO=bar".to_string()];
        let env = env_of("pi", Some("proteus/vega"), None, &user);
        assert_eq!(
            env,
            [
                "BEADS_ACTOR=proteus/vega",
                "VEGA_GATE_ROLE=reviewer",
                "FOO=bar"
            ]
        );
        // An --env BEADS_ACTOR replaces the lane's.
        let own = ["BEADS_ACTOR=me".to_string()];
        assert_eq!(
            env_of("pi", Some("proteus/vega"), None, &own),
            ["BEADS_ACTOR=me"]
        );
        assert!(env_of("pi", None, None, &[]).is_empty());
    }

    #[test]
    fn spawned_git_uses_batch_ssh_unless_overridden() {
        assert_eq!(
            spawn_env("codex", None, None, &[]),
            ["FORCE_COLOR=1", "GIT_SSH_COMMAND=ssh -o BatchMode=yes"]
        );
        let own = ["GIT_SSH_COMMAND=ssh -i key".to_string()];
        assert_eq!(spawn_env("pi", None, None, &own), own);
    }

    #[test]
    fn codex_defaults_to_basic_ansi_unless_explicitly_overridden() {
        let env = env_of("codex", Some("proteus/vega"), None, &["FOO=bar".into()]);
        assert_eq!(
            env,
            ["BEADS_ACTOR=proteus/vega", "FORCE_COLOR=1", "FOO=bar"]
        );
        assert_eq!(env_of("codex", None, None, &[]), ["FORCE_COLOR=1"]);
        assert_eq!(
            env_of("claude", None, None, &[]),
            ["CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false"]
        );
        let own = ["CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=true".to_string()];
        assert_eq!(
            env_of("claude", None, None, &own),
            own,
            "an explicit --env wins"
        );
        for value in ["0", "2", "3", ""] {
            let user = [format!("FORCE_COLOR={value}")];
            assert_eq!(env_of("codex", None, None, &user), user);
        }
        // Similar names do not suppress the default, and other kinds get no default.
        let user = ["FORCE_COLOR_EXTRA=3".into()];
        assert_eq!(
            env_of("codex", None, None, &user),
            ["FORCE_COLOR=1", "FORCE_COLOR_EXTRA=3"]
        );
        for kind in ["pi", "agy"] {
            assert!(env_of(kind, None, None, &[]).is_empty());
            let user = ["FORCE_COLOR=3".into()];
            assert_eq!(env_of(kind, None, None, &user), user);
        }
        // claude gets only its prompt-suggestion default, no colour default.
        let user = ["FORCE_COLOR=3".into()];
        assert_eq!(
            env_of("claude", None, None, &user),
            [
                "CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false",
                "FORCE_COLOR=3"
            ]
        );
    }

    fn sock_args(
        kind: &str,
        socket: Option<&str>,
        user: &[String],
        extra: &[String],
    ) -> Vec<String> {
        spawn_args(kind, &[("SSH_AUTH_SOCK", socket)], user, extra)
    }

    #[test]
    fn codex_spawn_args_keep_socket_in_tool_shells() {
        let defaults: Vec<String> = default_args("codex").iter().map(|s| (*s).into()).collect();
        assert_eq!(sock_args("codex", None, &[], &[]), defaults);
        for (socket, quoted) in [
            ("/tmp/caller agent.sock", r#""/tmp/caller agent.sock""#),
            ("", r#""""#),
            ("true", r#""true""#),
            ("a\"b\\c\nd", r#""a\"b\\c\nd""#),
            ("\u{7f}", r#""\u007f""#),
        ] {
            let args = sock_args("codex", Some(socket), &[], &[]);
            assert_eq!(&args[..defaults.len()], defaults);
            assert_eq!(args[defaults.len()], "-c");
            assert_eq!(
                args[defaults.len() + 1],
                format!("shell_environment_policy.set.SSH_AUTH_SOCK={quoted}")
            );
            assert_eq!(args.len(), defaults.len() + 2);
        }
        for value in ["/tmp/remote.sock", ""] {
            let user = [format!("SSH_AUTH_SOCK={value}")];
            for caller in [None, Some("/tmp/caller.sock")] {
                let args = sock_args("codex", caller, &user, &[]);
                assert_eq!(
                    args.last().unwrap(),
                    &format!(
                        "shell_environment_policy.set.SSH_AUTH_SOCK={}",
                        serde_json::to_string(value).unwrap()
                    )
                );
            }
        }
        // Duplicate --env: the last value wins.
        let user = ["SSH_AUTH_SOCK=/first".into(), "SSH_AUTH_SOCK=/last".into()];
        assert!(sock_args("codex", None, &user, &[])
            .last()
            .unwrap()
            .ends_with("=\"/last\""));
        let extra = [
            "-c".into(),
            "shell_environment_policy.set.SSH_AUTH_SOCK=\"/explicit\"".into(),
            "--config=shell_environment_policy.inherit=\"none\"".into(),
        ];
        let args = sock_args("codex", Some("/caller"), &user, &extra);
        assert_eq!(&args[args.len() - extra.len()..], extra);
        let similar = ["SSH_AUTH_SOCK_EXTRA=/ignored".into()];
        assert_eq!(sock_args("codex", None, &similar, &[]), defaults);
        for kind in ["claude", "pi", "agy"] {
            let expected: Vec<String> = default_args(kind)
                .iter()
                .map(|s| (*s).into())
                .chain(extra.iter().cloned())
                .collect();
            assert_eq!(sock_args(kind, Some("/caller"), &user, &extra), expected);
        }
    }

    #[test]
    fn spawn_env_forwards_caller_socket_unless_explicitly_overridden() {
        for kind in ["codex", "claude", "pi", "agy"] {
            for user in [vec![], vec!["FOO=bar".into()]] {
                let env = env_of(kind, None, Some("/tmp/caller agent.sock"), &user);
                assert!(env.contains(&"SSH_AUTH_SOCK=/tmp/caller agent.sock".into()));
                assert!(user.iter().all(|entry| env.contains(entry)));
            }
            for value in ["/tmp/user.sock", ""] {
                let user = [format!("SSH_AUTH_SOCK={value}")];
                for socket in [None, Some("/tmp/caller.sock")] {
                    let env = env_of(kind, None, socket, &user);
                    let sockets: Vec<_> = env
                        .iter()
                        .filter(|entry| entry.starts_with("SSH_AUTH_SOCK="))
                        .collect();
                    assert_eq!(sockets, [&user[0]]);
                }
            }
            let user = ["SSH_AUTH_SOCK_EXTRA=ignored".into()];
            let env = env_of(kind, None, Some("/tmp/caller.sock"), &user);
            assert!(env.contains(&"SSH_AUTH_SOCK=/tmp/caller.sock".into()));
            let env = env_of(kind, None, None, &[]);
            assert!(!env.iter().any(|entry| entry.starts_with("SSH_AUTH_SOCK=")));
            let env = env_of(kind, None, Some(""), &[]);
            assert!(env.contains(&"SSH_AUTH_SOCK=".into()));
        }
    }

    #[test]
    fn spawn_takes_repeatable_env_for_every_kind() {
        for kind in ["claude", "codex", "pi"] {
            let cli = Cli::try_parse_from([
                "vega-mux",
                "spawn",
                "rev",
                "--kind",
                kind,
                "--env",
                "VEGA_GATE_ROLE=reviewer",
                "--env",
                "FOO=bar",
            ])
            .unwrap();
            let Some(Cmd::Spawn { env, .. }) = cli.cmd else {
                panic!("not spawn")
            };
            assert_eq!(env, ["VEGA_GATE_ROLE=reviewer", "FOO=bar"]);
        }
        // codex inherits the pane env only without its shared daemon.
        assert!(default_args("codex").contains(&"--no-daemon"));
        assert!(
            Cli::try_parse_from(["vega-mux", "spawn", "rev", "--kind", "pi", "--env", "1=x"])
                .is_err()
        );
        assert!(
            Cli::try_parse_from(["vega-mux", "spawn", "--resume", "w1:p2", "--env", "A=b"])
                .is_err()
        );
    }

    #[test]
    fn skill_has_valid_frontmatter() {
        vega_plugin::assert_guide(SKILL, "mux");
    }
    use serde_json::json;

    #[test]
    fn strip_chrome_drops_blank_lines_and_claude_input_box() {
        let raw = "⏺ done\n\n  result line\n────────\n❯ \n────────\n  🧠 status bar\n";
        assert_eq!(strip_chrome(raw), vec!["⏺ done", "  result line"]);
    }

    #[test]
    fn strip_chrome_keeps_output_without_prompt() {
        assert_eq!(strip_chrome("a\n\nb\n"), vec!["a", "b"]);
    }

    // Samples from docs/design/vega-mux-battletest.md (F5).
    #[test]
    fn strip_chrome_drops_codex_prompt_status_and_popup_options() {
        let raw = "• answer\n  Set up security for Daybreak mode\n› 1. Set up security\n  Press a number to choose · esc to dismiss\n› Ask Codex to do anything\n  GPT-6.1-Sol medium · vega · main · Ready · Context 0% used\n  ← for agents · ? for shortcuts\n";
        assert_eq!(
            strip_chrome(raw),
            vec!["• answer", "  Set up security for Daybreak mode"]
        );
    }

    #[test]
    fn no_parent_spawns_get_no_done_footer_and_no_parent() {
        let (footer, parent) = handoff(true, Mode::Headless);
        assert_eq!(footer, Footer::Plain);
        assert!(!parent);
        assert_eq!(
            footer_text(footer, "w1:p1", "vega mux send w1:p1", None, false),
            ""
        );
        let (footer, parent) = handoff(false, Mode::Headless);
        assert!(parent);
        let task = footer_text(footer, "w1:p1", "vega mux send w1:p1", None, false);
        assert!(task.contains("No acknowledgement or progress mail"));
        assert!(
            task.contains("vega post done --to w1:p1 --outcome"),
            "{task}"
        );
        let remote = footer_text(footer, "w1:p1", "x", Some("proteus"), false);
        assert!(
            remote.contains("vega post done --to w1:p1 --host proteus"),
            "{remote}"
        );
        // A kept brief carries the choice to `spawn --resume`.
        let kept = KeptBrief {
            name: "gate-x".into(),
            brief: "review".into(),
            no_parent: true,
            ..Default::default()
        };
        assert_eq!(
            handoff(kept.no_parent, Mode::Headed),
            (Footer::Plain, false)
        );
    }

    #[test]
    fn strip_chrome_drops_pi_input_box_and_status() {
        let raw = "pong\n──────────────────\n\n──────────────────\n~/src/durandom/vega (main)\n$0.000 (sub) 0.0%/500k (auto)   (xai) grok-4.7 • medium\n◆ 1 checkpoint\n";
        assert_eq!(strip_chrome(raw), vec!["pong"]);
    }

    #[test]
    fn strip_chrome_only_looks_at_the_tail() {
        let mut raw = String::from("──────────\nkept\n");
        for i in 0..CHROME_TAIL {
            raw.push_str(&format!("line {i}\n"));
        }
        assert_eq!(strip_chrome(&raw).len(), CHROME_TAIL + 2);
    }

    #[test]
    fn expand_home_only_touches_a_leading_tilde() {
        assert_eq!(expand_home("~/src/x", "/home/m"), "/home/m/src/x");
        assert_eq!(expand_home("~", "/home/m"), "/home/m");
        assert_eq!(expand_home("/abs/~x", "/home/m"), "/abs/~x");
        assert_eq!(expand_home("~other/x", "/home/m"), "~other/x");
    }

    #[test]
    fn clean_title_strips_terminal_title_noise() {
        let cwd = "/Users/x/src/durandom/vega";
        assert_eq!(clean_title("vega", cwd), "-");
        assert_eq!(clean_title("π - vega", cwd), "-");
        assert_eq!(clean_title("[ ! ] Action Required | vega", cwd), "-");
        assert_eq!(clean_title("Fix auth bug", cwd), "Fix auth bug");
        assert_eq!(clean_title("", cwd), "-");
        assert_eq!(clean_title("vega ⠹", cwd), "-");
    }

    #[test]
    fn validate_rejects_empty_target() {
        let send = |t: &str| Cmd::Send {
            target: t.into(),
            text: Some("hi".into()),
            file: None,
            now: false,
        };
        assert_eq!(validate(&send("")).unwrap().message, "target is empty");
        assert!(validate(&send("t7")).is_none());
    }

    #[test]
    fn read_text_takes_arg_or_file_and_rejects_empty() {
        assert_eq!(
            read_text(Some("hi"), None, "message").unwrap().as_deref(),
            Some("hi")
        );
        assert_eq!(read_text(None, None, "prompt").unwrap(), None);
        assert_eq!(
            read_text(Some(" \n"), None, "message").unwrap_err().message,
            "message text is empty"
        );
        let f = std::env::temp_dir().join(format!("vega-mux-test-{}", std::process::id()));
        std::fs::write(&f, "it's \"quoted\" $x\n").unwrap();
        let got = read_text(None, Some(&f), "prompt").unwrap();
        std::fs::remove_file(&f).unwrap();
        assert_eq!(got.as_deref(), Some("it's \"quoted\" $x\n"));
        let missing = PathBuf::from("/nonexistent/vega-mux");
        assert_eq!(
            read_text(None, Some(&missing), "prompt").unwrap_err().code,
            "usage"
        );
    }

    #[test]
    fn task_footer_routes_questions_by_mode() {
        for quarantined in [false, true] {
            for (mode, question) in [
                (Mode::Headed, "ask the user in your pane."),
                (
                    Mode::Headless,
                    "ask me, never the user in your pane: vega post send --host proteus w1:p1",
                ),
            ] {
                let (footer, _) = handoff(false, mode);
                let text = footer_text(footer, "w1:p1", "x", Some("proteus"), quarantined);
                if quarantined {
                    assert!(text.contains("ask the user in your pane."), "{text}");
                } else {
                    assert!(text.contains(question), "{text}");
                }
                assert_eq!(
                    text.contains("never the user"),
                    mode == Mode::Headless && !quarantined
                );
            }
        }
    }

    #[test]
    fn spawn_records_headless_by_default_and_headed_on_request() {
        // Isolate state in a subprocess so parallel tests keep their own env.
        if env::var_os("VEGA_MUX_MODE_TEST").is_none() {
            let dir = env::temp_dir().join(format!("vega-mux-mode-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let output = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "tests::spawn_records_headless_by_default_and_headed_on_request",
                    "--nocapture",
                ])
                .env("VEGA_MUX_MODE_TEST", "1")
                .env("XDG_STATE_HOME", &dir)
                .output()
                .unwrap();
            std::fs::remove_dir_all(dir).unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            return;
        }
        let pane = format!("mux-mode-test-{}", std::process::id());
        for (flags, expected) in [
            (vec![], Mode::Headless),
            (vec!["--headless"], Mode::Headless),
            (vec!["--headed"], Mode::Headed),
            (vec!["--interactive"], Mode::Headed),
        ] {
            let mut args = vec!["vega-mux", "spawn", "fix", "--kind", "codex"];
            args.extend(flags);
            let cli = Cli::try_parse_from(args).unwrap();
            let Some(Cmd::Spawn { headed, .. }) = cli.cmd else {
                panic!("not spawn")
            };
            save_mode(None, &pane, "fix", spawn_mode(headed));
            assert_eq!(mode_of(None, &pane, "fix"), expected);
            let unnamed =
                json!({"pane_id": pane, "name": "", "agent": "codex", "cwd": "/checkout"});
            // No brief (including spawn without --prompt): never write "-".
            for request in [None, Some(ModeArg::Headless), Some(ModeArg::Headed)] {
                assert_eq!(
                    agent_mode(&unnamed, request).unwrap_err().code,
                    "agent_not_ready"
                );
                assert_eq!(mode_of(None, &pane, "fix"), expected);
            }
            let record = KeptBrief {
                name: "fix".into(),
                kind: "codex".into(),
                cwd: "/checkout".into(),
                brief: "task".into(),
                ..Default::default()
            };
            assert!(keep_brief(&pane, &record));
            let mut agent =
                json!({"pane_id": pane, "name": "", "agent": "codex", "cwd": "/checkout"});
            // Both show and mode resolve the same startup identity; a mode
            // update must not replace the saved name with the placeholder.
            let name = mode_agent_name(&agent);
            assert_eq!(name, "fix");
            assert_eq!(mode_of(None, &pane, &name), expected);
            let requested = if expected == Mode::Headed {
                ModeArg::Headed
            } else {
                ModeArg::Headless
            };
            assert_eq!(
                agent_mode(&agent, Some(requested)).unwrap(),
                ("fix".into(), expected)
            );
            // The brief delivery shared by spawn and resume uses this record.
            let resumed = kept_brief(&pane).unwrap();
            assert!(same_agent(&resumed, &agent));
            let (footer, _) = handoff(false, mode_of(None, &pane, &resumed.name));
            assert_eq!(footer, Footer::Task(expected));
            agent["name"] = json!("replacement");
            assert_eq!(mode_agent_name(&agent), "replacement");
            agent["name"] = json!("");
            agent["agent"] = json!("claude");
            assert_eq!(mode_agent_name(&agent), "-");
            assert!(agent_mode(&agent, Some(ModeArg::Headless)).is_err());
            assert_eq!(mode_of(None, &pane, "fix"), expected);
            drop_kept_brief(&pane);
            forget(&pane);
        }
        assert!(!state_file("modes", &pane).unwrap().exists());
        assert_eq!(mode_of(None, &pane, "fix"), Mode::Headless);
    }

    #[test]
    fn spawn_flags_parse_and_conflict() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["vega mux"], args].concat());
        assert!(parse(&["spawn","a","--kind","codex","--dispatch","d1"]).is_err());
        assert!(parse(&["spawn","a","--kind","codex","--bead","a","--dispatch","d1"]).is_ok());
        assert!(parse(&["spawn","--resume","t9","--bead","a","--dispatch","d1"]).is_err());
        assert!(parse(&[
            "spawn",
            "a",
            "--kind",
            "pi",
            "--worktree",
            "b",
            "--base",
            "origin/main"
        ])
        .is_ok());
        assert!(parse(&[
            "spawn",
            "a",
            "--kind",
            "pi",
            "--worktree",
            "b",
            "--at",
            "tab"
        ])
        .is_err());
        assert!(parse(&["spawn", "a", "--kind", "pi", "--base", "main"]).is_err());
        assert!(parse(&[
            "spawn",
            "a",
            "--kind",
            "pi",
            "--prompt",
            "x",
            "--prompt-file",
            "f"
        ])
        .is_err());
        assert!(parse(&["spawn", "--resume", "w1:p2"]).is_ok());
        assert!(parse(&["spawn", "a", "--resume", "w1:p2"]).is_err());
        assert!(parse(&["spawn", "--resume", "w1:p2", "--prompt", "x"]).is_err());
        assert!(parse(&["spawn", "a", "--kind", "codex", "--no-parent"]).is_ok());
        assert!(parse(&["spawn", "--resume", "w1:p2", "--no-parent"]).is_err());
        assert!(parse(&["spawn", "--resume", "w1:p2", "--headless"]).is_err());
        assert!(parse(&["spawn", "--resume", "w1:p2", "--headed"]).is_err());
        assert!(parse(&["spawn", "a", "--kind", "codex", "--headed", "--headless"]).is_err());
        assert!(parse(&["spawn", "a"]).is_err());
        assert!(parse(&["send", "a", "--file", "f"]).is_ok());
        assert!(parse(&["send", "a", "x", "--file", "f"]).is_err());
        assert!(parse(&["send", "a"]).is_err());
    }

    #[test]
    fn agent_table_has_kind_and_name_with_dash_for_unnamed() {
        let a = [
            json!({"pane_id": "w1:p2", "agent": "codex", "name": "rev", "agent_status": "working",
                   "cwd": "/srv/x", "terminal_title_stripped": "Review PR"}),
            json!({"pane_id": "w1:p3", "agent": "claude", "agent_status": "idle",
                   "cwd": "/srv/y", "terminal_title_stripped": "y"}),
        ];
        let refs: Vec<&Value> = a.iter().collect();
        assert_eq!(
            agent_table(&refs),
            vec![
                "agents[2]{pane,kind,name,status,cwd,title}:",
                "  w1:p2,codex,rev,working,/srv/x,Review PR",
                "  w1:p3,claude,-,idle,/srv/y,-",
            ]
        );
    }

    #[test]
    fn agent_table_drops_name_column_when_no_agent_has_one() {
        let a = [
            json!({"pane_id": "w1:p3", "agent": "pi", "name": "", "agent_status": "idle",
                        "cwd": "/srv/y", "terminal_title_stripped": "Fix bug"}),
        ];
        let refs: Vec<&Value> = a.iter().collect();
        assert_eq!(
            agent_table(&refs),
            vec![
                "agents[1]{pane,kind,status,cwd,title}:",
                "  w1:p3,pi,idle,/srv/y,Fix bug",
            ]
        );
    }

    #[test]
    fn title_falls_back_to_the_saved_task() {
        let codex = json!({"name": "rev", "cwd": "/srv/api", "terminal_title_stripped": "api ⠹"});
        assert_eq!(
            title_of(&codex, Some("Review the auth PR")),
            "Review the auth PR"
        );
        assert_eq!(title_of(&codex, Some("3")), "-");
        assert_eq!(title_of(&codex, Some("rev")), "-");
        assert_eq!(title_of(&codex, None), "-");
        // A real terminal title (Claude's summary) wins over the saved task.
        let claude = json!({"cwd": "/srv/api", "terminal_title_stripped": "Fix login bug"});
        assert_eq!(title_of(&claude, Some("Old task")), "Fix login bug");
    }

    #[test]
    fn task_label_is_the_first_non_empty_line() {
        assert_eq!(
            task_label("\n  Run the tests.\nThen report.").as_deref(),
            Some("Run the tests.")
        );
        assert_eq!(task_label(" \n"), None);
    }

    #[test]
    fn shorten_adds_ellipsis_only_when_needed() {
        assert_eq!(shorten("abc", 5), "abc");
        assert_eq!(shorten("abcdefg", 5), "abcd…");
    }

    #[test]
    fn agent_names_follow_the_naming_rule() {
        assert!(valid_agent_name("rev"));
        assert!(valid_agent_name("link-parsing"));
        assert!(!valid_agent_name("api_2"));
        assert!(!valid_agent_name("own-bead-sk-jay0-6-92-and-more"));
        assert!(!valid_agent_name("Rev"));
        assert!(!valid_agent_name("2api"));
        assert!(!valid_agent_name(""));
        assert!(!valid_agent_name(&"a".repeat(33)));
    }

    #[test]
    fn codex_spawns_without_daemon_or_update_check() {
        assert_eq!(default_args("codex")[0], "--no-daemon");
        assert!(default_args("codex")
            .windows(2)
            .any(|w| w == ["-c", "check_for_update_on_startup=false"]));
    }

    #[test]
    fn resume_matches_a_pane_that_lost_its_agent_name() {
        let record = KeptBrief {
            name: "rbr-unit-audit".into(),
            kind: "codex".into(),
            cwd: "/srv/rally".into(),
            brief: "audit".into(),
            no_parent: false,
        };
        // At codex's update screen: kind and cwd, no name.
        let nameless = json!({"agent": "codex", "agent_status": "unknown", "cwd": "/srv/rally"});
        assert!(same_agent(&record, &nameless));
        assert!(same_agent(
            &record,
            &json!({"agent": "codex", "name": "", "cwd": "/srv/rally"})
        ));
        assert!(same_agent(
            &record,
            &json!({"agent": "codex", "name": "rbr-unit-audit", "cwd": "/x"})
        ));
        // Another agent, kind or folder: the pane was reused.
        assert!(!same_agent(
            &record,
            &json!({"agent": "codex", "name": "other", "cwd": "/srv/rally"})
        ));
        assert!(!same_agent(
            &record,
            &json!({"agent": "claude", "cwd": "/srv/rally"})
        ));
        assert!(!same_agent(
            &record,
            &json!({"agent": "codex", "cwd": "/srv/other"})
        ));
        // Records from before kind and cwd were kept need the name.
        let old = KeptBrief {
            kind: String::new(),
            cwd: String::new(),
            ..record
        };
        assert!(!same_agent(&old, &nameless));
        assert!(default_args("unknown").is_empty());
    }
}
