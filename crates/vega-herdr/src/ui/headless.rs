use super::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct Headless;

impl Ui for Headless {
    fn kind(&self) -> UiKind {
        UiKind::Headless
    }
    fn place(&self, spec: &mut Spawn, place: &Place, mux: &dyn Mux) -> Result<Placed, Failure> {
        if matches!(place, Place::Background) {
            return Ok(Placed::Unplaced);
        }
        if spec.machine.is_some() {
            return herdr_app::place_remote(spec, mux);
        } else {
            // As in the original tab fallback, preserve the caller's space when known.
            if let Some(own) = mux.own().ok().flatten() {
                if let Some(space) = mux.get(&own)?.meta.get("herdr.space") {
                    spec.meta.insert("herdr.space".into(), space.clone());
                }
            }
            if matches!(place, Place::NewSpace { .. }) {
                println!("placement: no local herdr-app; started as a tab in the caller's space");
            }
        }
        Ok(Placed::Unplaced)
    }
    fn placed(&self, t: &Terminal, placed: &Placed) -> Result<(), Failure> {
        herdr_app::HerdrApp.placed(t, placed)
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
