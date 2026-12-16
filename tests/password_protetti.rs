//! Apertura autenticata senza rimuovere la protezione dai byte originali.
#![cfg(unix)]
use std::path::Path;
use studio_pdf::{
    crypto::{protect, Protection},
    Engine, Result,
};

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn apertura_password_cache_e_sola_lettura() -> Result<()> {
    let original = include_bytes!("../output/pdf/B-destinazione.pdf");
    let options = Protection {
        opening_password: "Apertura-2026".into(),
        owner_password: "Permessi-2026".into(),
        ..Default::default()
    };
    let protected = protect(original, &options)?;
    let unchanged = protected.clone();
    let library = std::env::var_os("PDFIUM_LIB").ok_or("Impostare PDFIUM_LIB")?;
    let engine = Engine::load(Path::new(&library))?;
    assert!(engine.page_count(&protected).is_err());
    assert!(engine.authenticate(&protected, "sbagliata").is_err());
    assert!(engine.page_count(&protected).is_err());
    engine.authenticate(&protected, &options.opening_password)?;
    assert_eq!(engine.page_count(&protected)?, 2);
    assert!(engine.preview(&protected, 0)?.read_only);
    assert!(engine
        .replace_text(&protected, 0, "Roma", "Milano")
        .is_err());
    assert_eq!(&*protected, &*unchanged);
    engine.forget_password(&protected);
    assert!(engine.page_count(&protected).is_err());
    Ok(())
}
