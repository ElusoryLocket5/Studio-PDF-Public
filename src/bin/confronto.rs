//! Esegue sul materiale sintetico la sequenza verificata in PDF Architect 10.
use std::{env, fs, path::PathBuf};
use studio_pdf::{Engine, History, Offset, Result, Snapshot};

fn main() -> Result<()> {
    let lib = env::var_os("PDFIUM_LIB").ok_or("Indicare il percorso di PDFium in PDFIUM_LIB.")?;
    let engine = Engine::load(&PathBuf::from(lib))?;
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("output/pdf");
    let out = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| dir.join("D-risultato-Rust.pdf"));
    let mut b = History::new(fs::read(dir.join("B-destinazione.pdf"))?.into());
    b.apply(engine.replace_text(b.current(), 0, "Roma", "Città di Forlì")?);
    println!("Sostituzione verificata su pagina 1");
    let selection = {
        let a: Snapshot = fs::read(dir.join("A-origine.pdf"))?.into();
        engine.select(&a, 0, [35., 134., 532., 276.])?
    };
    if selection.count() != 5 {
        return Err("La selezione di prova deve contenere cinque oggetti.".into());
    }
    let image_index = engine.object_count(b.current(), 0)?;
    let edited = b.current().clone();
    b.apply(engine.paste(b.current(), 0, &selection, Offset { x: 12., y: -12. })?);
    let pasted = b.current().clone();
    if !b.undo() || b.current() != &edited || !b.redo() || b.current() != &pasted {
        return Err("Cronologia incoerente.".into());
    }
    println!("Cinque oggetti trasferiti, Annulla e Ripeti verificati");
    // Delta misurato nel file di riferimento dopo il trascinamento manuale.
    b.apply(engine.move_image(
        b.current(),
        0,
        image_index,
        Offset {
            x: -0.95798,
            y: 14.,
        },
    )?);
    // Prova di modificabilità a file riaperto. Lascia intatto il titolo nella copia finale.
    engine.replace_text(b.current(), 0, "Percorso fluviale", "Percorso pedonale")?;
    b.save_copy(&out)?;
    println!(
        "Titolo nuovamente modificabile. Copia salvata in {}",
        out.display()
    );
    Ok(())
}
