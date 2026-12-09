//! Screen placement and attention, independent of Mux. See `docs/design/mux-decoupling.md`.
use crate::{
    mux::{Mux, Spawn, Terminal, TerminalId},
    notes::Note,
    Failure,
};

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
pub enum Placed {
    Unplaced,
    HerdrApp(herdr_app::Placement),
}

pub trait Ui {
    fn kind(&self) -> UiKind;
    fn place(&self, spec: &mut Spawn, place: &Place, mux: &dyn Mux) -> Result<Placed, Failure>;
    fn placed(&self, t: &Terminal, placed: &Placed) -> Result<(), Failure>;
    fn focus(&self, id: &TerminalId) -> Result<(), Failure>;
    fn toast(&self, note: &Note) -> Result<(), Failure>;
}

/// Detect the UI independently from the terminal backend.
pub fn current() -> Box<dyn Ui> {
    if herdr_app::reachable() {
        Box::new(herdr_app::HerdrApp)
    } else {
        Box::new(headless::Headless)
    }
}
