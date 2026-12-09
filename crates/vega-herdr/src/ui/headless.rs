use super::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct Headless;

impl Ui for Headless {
    fn kind(&self) -> UiKind {
        UiKind::Headless
    }
    fn place(&self, spec: &mut Spawn, place: &Place, _mux: &dyn Mux) -> Result<Placed, Failure> {
        if matches!(place, Place::Background) {
            return Ok(Placed::Unplaced);
        }
        if let Some(target) = &spec.machine {
            println!("placement: child remains unplaced (no reachable herdr-app placement); open herdr-app on a saved hc host connected to {target} and retry placement there");
        } else if matches!(place, Place::NewSpace { .. }) {
            println!("placement: no local herdr-app; started as a tab in the caller's space");
        }
        Ok(Placed::Unplaced)
    }
    fn placed(&self, _t: &Terminal, _placed: &Placed) -> Result<(), Failure> {
        Ok(())
    }
    fn focus(&self, _id: &TerminalId) -> Result<(), Failure> {
        Err(Failure::new(
            "app_unavailable",
            "no local app socket",
            "open herdr-app",
        ))
    }
    fn toast(&self, note: &Note) -> Result<(), Failure> {
        crate::notes::toast(&note.title, &note.body)
    }
}
