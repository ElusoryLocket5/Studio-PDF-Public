use std::{env, path::PathBuf, sync::Arc};
use studio_pdf::{Engine, History, Kind, Offset, Result, Snapshot};

const ORIGINE: &[u8] = include_bytes!("../output/pdf/A-origine.pdf");
const DESTINAZIONE: &[u8] = include_bytes!("../output/pdf/B-destinazione.pdf");

#[test]
fn cronologie_separate_e_nuova_modifica_dopo_annulla() {
    let a = History::new(Arc::from(ORIGINE));
    let mut b = History::new(Arc::from(DESTINAZIONE));
    assert!(!b.undo());
    b.apply(Arc::from([1_u8]));
    b.apply(Arc::from([2_u8]));
    assert!(b.undo() && b.redo() && b.undo());
    assert_eq!(&**b.current(), &[1]);
    b.apply(Arc::from([3_u8]));
    assert!(!b.redo());
    assert!(b.undo() && b.undo());
    assert_eq!(&**b.current(), DESTINAZIONE);
    assert!(!a.can_undo() && !a.can_redo());
    assert_eq!(&**a.current(), ORIGINE);
}

#[test]
fn salvataggio_su_nome_esistente_rifiutato() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("output/pdf/A-origine.pdf");
    // Tenta di salvare lo stesso contenuto, anche se il controllo dovesse regredire.
    let a = History::new(Arc::from(ORIGINE));
    let err = a.save_copy(&path).unwrap_err();
    assert_eq!(
        err.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::AlreadyExists
    );
}

#[test]
#[ignore = "richiede PDFIUM_LIB"]
fn percorso_su_due_documenti() -> Result<()> {
    let engine = Engine::load(&PathBuf::from(
        env::var_os("PDFIUM_LIB").ok_or("Serve PDFIUM_LIB")?,
    ))?;
    let mut b = History::new(Arc::from(DESTINAZIONE));
    let start = engine.preview(b.current(), 0)?;
    assert!(!start.read_only);
    assert_eq!(start.pages, 2);
    assert_eq!(start.items.len(), 10);
    assert_eq!(start.points, [620., 480.]);
    assert_eq!(start.rgba.len(), start.size[0] * start.size[1] * 4);
    assert!(!engine.preview(b.current(), 1)?.read_only);
    assert_eq!(engine.preview(b.current(), 1)?.rotation, 1);
    assert!(engine.preview(b.current(), -1).is_err());
    assert!(engine.preview(b.current(), 2).is_err());
    assert!(engine
        .replace_text(b.current(), 0, "Roma", "riga\nnuova")
        .is_err());
    assert!(engine.replace_text(b.current(), 0, "Rom", "test").is_err());
    assert!(engine.replace_text(b.current(), 0, "Roma", "").is_err());
    assert!(engine.select(b.current(), 0, [2., 3., 1., 2.]).is_err());
    assert!(engine.select(b.current(), 0, [0., 0., 1., 1.]).is_err());
    assert!(engine
        .select(b.current(), 0, [0., 0., f32::NAN, 1.])
        .is_err());
    assert!(engine
        .move_image(b.current(), 0, 1, Offset { x: 0., y: 0. })
        .is_err());
    assert!(!b.can_undo());
    let corrected = engine.replace_text(b.current(), 0, "Roma", "Città di Forlì")?;
    b.apply(corrected.clone());
    let sel = {
        let a: Snapshot = Arc::from(ORIGINE);
        let sel = engine.select(&a, 0, [35., 134., 532., 276.])?;
        assert_eq!(sel.count(), 5);
        let single = engine.select_item(&a, 0, sel.indices()[0])?;
        assert_eq!(single.count(), 1);
        sel
    };
    let pasted = engine.paste(b.current(), 0, &sel, Offset { x: 12., y: -12. })?;
    b.apply(pasted.clone());
    assert!(b.undo());
    assert_eq!(b.current(), &corrected);
    assert!(b.redo());
    assert_eq!(b.current(), &pasted);
    let first = engine.preview(b.current(), 0)?;
    assert_eq!(first.items.len(), 15);
    let image = first
        .items
        .iter()
        .position(|o| matches!(o.kind, Kind::Image))
        .unwrap();
    let moved = engine.move_image(b.current(), 0, image, Offset { x: 0., y: 14. })?;
    let second = engine.preview(&moved, 0)?;
    for (n, (before, after)) in first.items.iter().zip(&second.items).enumerate() {
        let mut expected = before.bounds;
        if n == image {
            expected[1] += 14.;
            expected[3] += 14.;
        }
        for (x, y) in after.bounds.iter().zip(expected) {
            assert!((x - y).abs() < 0.01);
        }
    }
    engine.replace_text(&moved, 0, "Percorso fluviale", "Percorso pedonale")?;
    // Impedisce di reintrodurre il PDF con due glifi mancanti osservato con Vera.
    let err = engine
        .replace_text(DESTINAZIONE, 1, "Roma", "Città di Forlì")
        .unwrap_err();
    assert!(err.to_string().contains("font incorporato"));
    Ok(())
}
