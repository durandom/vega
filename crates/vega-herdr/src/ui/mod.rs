//! Screen placement and attention, independent of Mux. See `docs/design/mux-decoupling.md`.
use crate::{
    mux::{Mux, Spawn, Terminal, TerminalId},
    notes::Note,
    Failure,
};

pub mod api;
pub mod headless;
pub mod herdr_app;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Tab,
    NewSpace { name: String },
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiKind {
    HerdrApp,
    Headless,
}

/// Opaque adapter state carried from before spawn to after spawn.
#[derive(Debug)]
pub enum Placed {
    Unplaced,
    HerdrApp(herdr_app::Placement),
}

impl Placed {
    /// Undo terminal creation owned by placement when the program never starts.
    pub fn cancel(&self, mux: &dyn Mux) {
        let placeholder = match self {
            Self::HerdrApp(herdr_app::Placement::Remote(p)) => p.placeholder.as_deref(),
            Self::HerdrApp(herdr_app::Placement::Space { placeholder, .. }) => {
                placeholder.as_deref()
            }
            _ => None,
        };
        if let Some(id) = placeholder.and_then(TerminalId::parse) {
            for result in [mux.kill(&id), mux.remove(&id)] {
                if let Err(f) = result {
                    eprintln!(
                        "warning: cannot clean up placement shell {id} ({})",
                        f.message
                    );
                }
            }
        }
    }
}

pub trait Ui {
    fn kind(&self) -> UiKind;
    fn place(&self, spec: &mut Spawn, place: &Place, mux: &dyn Mux) -> Result<Placed, Failure>;
    fn placed(&self, t: &Terminal, placed: &Placed) -> Result<(), Failure>;
    fn focus(&self, id: &TerminalId) -> Result<(), Failure>;
    fn toast(&self, note: &Note) -> Result<(), Failure>;
}

/// Detect placement for this target: a local app, or a reachable app on a saved
/// host for remote terminals. Detection only reads; it never creates a space.
pub fn detect(machine: Option<&str>) -> Box<dyn Ui> {
    if herdr_app::reachable()
        || machine.is_some() && crate::mux::current().is_ok_and(herdr_app::remote_reachable)
    {
        Box::new(herdr_app::HerdrApp::default())
    } else if let Some(ui) = machine
        .is_none()
        .then(herdr_app::HerdrApp::offline_for_caller)
        .flatten()
    {
        Box::new(ui)
    } else {
        Box::new(headless::Headless)
    }
}

/// Detect the UI for local operations.
pub fn current() -> Box<dyn Ui> {
    detect(None)
}
