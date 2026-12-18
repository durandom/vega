//! Standalone target retained for native packaging and contract comparisons.
use std::collections::BTreeSet;
use std::process::{Command, ExitCode};
use vega_skills::Guides;

#[derive(Default)]
struct PathGuides(std::cell::OnceCell<BTreeSet<String>>);

impl Guides for PathGuides {
    fn names(&self) -> BTreeSet<String> {
        self.0.get_or_init(vega_plugin::plugins).clone()
    }

    fn load(&self, name: &str) -> Result<Option<String>, String> {
        if !self.0.get_or_init(vega_plugin::plugins).contains(name) {
            return Ok(None);
        }
        if name == "skills" {
            return Ok(Some(vega_skills::guide().into()));
        }
        let bin = format!("vega-{name}");
        let path = vega_plugin::find_on_path(&bin)
            .ok_or_else(|| format!("no guide: {bin} not on PATH"))?;
        vega_skills::probe(name, Command::new(path)).map(Some)
    }
}

fn main() -> ExitCode {
    vega_skills::run(
        env!("CARGO_BIN_NAME"),
        std::env::args_os().skip(1).collect(),
        &PathGuides::default(),
    )
}
