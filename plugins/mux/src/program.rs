//! Explicit placement for a newly created standalone program.
use vega_herdr::{mux, ui, Failure};

#[derive(clap::Args)]
pub struct Run {
    #[arg(long)]
    pub json: bool,
    #[arg(long)]
    keep: bool,
    /// Ask the running herdr-app on the program's host to open a tab
    #[arg(long)]
    tab: bool,
    #[arg(long)]
    name: Option<String>,
    #[arg(long)]
    cwd: Option<String>,
    /// Vega/UI metadata KEY=VALUE (repeatable)
    #[arg(long)]
    pub meta: Vec<String>,
    #[arg(last = true)]
    argv: Vec<String>,
}

impl Run {
    pub fn start(self, machine: Option<String>) -> Result<(), Failure> {
        if self.tab {
            if mux::current()?.backend() != mux::Backend::Hc {
                return Err(Failure::new(
                    "mux_unsupported",
                    "--tab needs an hc terminal",
                    "omit --tab on this backend",
                ));
            }
            if let Some(host) = machine.as_deref() {
                vega_herdr::hc::check_direction(host)?;
            }
            if self
                .meta
                .iter()
                .filter_map(|m| m.split_once('='))
                .any(|(key, _)| ui::herdr_app::reserved_layout(key))
            {
                return Err(Failure::new(
                    "usage",
                    "--tab is only for unplaced standalone programs",
                    "omit --tab or the agent and layout metadata",
                ));
            }
        }
        let terminal = mux::inventory::run(
            self.json, self.keep, self.name, self.cwd, self.meta, self.argv, machine,
        )?;
        if self.tab {
            // The program already exists. Never start it again or try a
            // different window after an ambiguous placement reply.
            if let Err(f) = ui::api::owner_tab(&terminal.id) {
                eprintln!(
                    "warning: {} started but its tab was not confirmed ({}: {}). \
                     Check the app on the program's host before retrying.",
                    terminal.id.record_address(),
                    f.code,
                    vega_herdr::cell(&f.message)
                );
            }
        }
        Ok(())
    }
}
