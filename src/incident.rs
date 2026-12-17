//! Solo classificazione. Il motore conserva l'errore originale per il messaggio
//! locale e non conosce né prepara rapporti o destinazioni di rete.
use std::{error::Error, fmt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incident {
    Preview,
    TextBackdrop,
    TextGeometry,
    GraphicBackdrop,
    GraphicGeometry,
    SaveWrite,
    SaveReplace,
    SaveVerify,
    SignatureCapture,
    SignatureInsert,
}

#[derive(Debug)]
struct Classified(Incident, Box<dyn Error>);

impl fmt::Display for Classified {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.1, f)
    }
}
impl Error for Classified {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.1.as_ref())
    }
}

impl Incident {
    pub fn classify(self, error: impl Into<Box<dyn Error>>) -> Box<dyn Error> {
        Box::new(Classified(self, error.into()))
    }

    pub fn from_error(error: &(dyn Error + 'static)) -> Option<Self> {
        error.downcast_ref::<Classified>().map(|e| e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messaggio_identico_senza_classificazione_per_somiglianza() {
        let local = "scrittura_fallita · percorso sensibile";
        let e: Box<dyn Error> = local.into();
        assert_eq!(Incident::from_error(e.as_ref()), None);
        let e = Incident::SaveWrite.classify(e);
        assert_eq!(e.to_string(), local);
        assert_eq!(Incident::from_error(e.as_ref()), Some(Incident::SaveWrite));
    }
}
