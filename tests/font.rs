//! Font reali: identità, incorporazione e sostituzione esplicita di un subset.
use studio_pdf::{Engine, Result, Style, Typeface};

#[test]
fn grassetto_e_corsivo_rimangono_nella_famiglia() {
    assert_eq!(
        Typeface::Times.with_traits(true, true),
        Typeface::TimesBoldItalic
    );
    assert_eq!(
        Typeface::Courier.with_traits(true, false),
        Typeface::CourierBold
    );
    assert_eq!(
        Typeface::CourierBold.with_traits(false, true),
        Typeface::CourierItalic
    );
    assert_eq!(
        Typeface::from_name("ABCDEF+Times-BoldItalic"),
        Typeface::TimesBoldItalic
    );
    let unknown = Typeface::from_name("StudioPdfFontInesistente-Bold");
    assert!(matches!(unknown, Typeface::Original(_)));
    assert_eq!(unknown.with_traits(false, true), unknown);
    assert_eq!(unknown.label(), "StudioPdfFontInesistente-Bold");
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB e font di macOS"]
fn font_installati_incorporati_e_modificabili_dopo_riapertura() -> Result<()> {
    let engine = Engine::load(&std::path::PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))?;
    let fonts = studio_pdf::fonts::installed();
    let mut families = Vec::new();
    let mut document = engine.blank()?;
    for (row, family) in ["Arial", "Times New Roman"].into_iter().enumerate() {
        let regular = fonts
            .iter()
            .find(|f| f.family == family && !f.bold && !f.italic && f.unavailable.is_none())
            .ok_or("Font campione assente")?;
        let face = Typeface::System(regular.id).with_traits(true, true);
        assert!(face.bold() && face.italic(), "{family}");
        let label = face.label().to_string();
        assert!(label.starts_with(family));
        families.push(label);
        let style = Style {
            face,
            size: 20.,
            rgb: [25, 60, 90],
        };
        document = engine.insert_text(
            &document,
            0,
            [50., 700. - row as f32 * 60.],
            "Città di Forlì – 2026",
            style,
        )?;
        let at = engine.object_count(&document, 0)? - 1;
        let loaded = engine.style_at(&document, 0, at)?;
        assert!(matches!(loaded.face, Typeface::Document(_)));
        assert_eq!(loaded.face.label(), face.label());
        // Scegliere esplicitamente la stessa faccia carica il font completo:
        // non conserva per errore un sottoinsieme non estendibile.
        document = engine.edit_line(&document, 0, at, "È già un’altra città – 2027", style)?;
        let preview = engine.preview(&document, 0)?;
        assert!(preview.items.iter().any(
            |i| matches!(&i.kind,studio_pdf::Kind::Text(s) if s=="È già un’altra città – 2027")
        ));
    }
    assert_ne!(families[0], families[1]);
    let pdf = lopdf::Document::load_mem(&document)?;
    let embedded = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.has(b"FontFile2"))
        .count();
    assert!(
        embedded >= 2,
        "Devono esserci due font TrueType incorporati"
    );
    assert_eq!(engine.page_count(&document)?, 1);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "richiede PDFIUM_LIB e collezione TrueType macOS"]
fn collezione_ttc_estratta_con_checksum_e_font_corretti() -> Result<()> {
    let (font, bytes) = studio_pdf::fonts::installed()
        .iter()
        .filter(|f| f.unavailable.is_none() && f.collection)
        .find_map(|f| {
            studio_pdf::fonts::font_bytes(f.id, "Città di Forlì")
                .ok()
                .map(|b| (f, b))
        })
        .ok_or("Collezione TrueType latina non disponibile")?;
    let face = ttf_parser::Face::parse(&bytes, 0)?;
    assert!(face.glyph_index('à').is_some());
    let checksum = bytes.chunks(4).fold(0u32, |sum, chunk| {
        let mut b = [0; 4];
        b[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(b))
    });
    assert_eq!(checksum, 0xB1B0AFBA);
    let engine = Engine::load(&std::path::PathBuf::from(
        std::env::var_os("PDFIUM_LIB").ok_or("PDFIUM_LIB")?,
    ))?;
    let pdf = engine.insert_text(
        &engine.blank()?,
        0,
        [50., 700.],
        "Città di Forlì",
        Style {
            face: Typeface::System(font.id),
            ..Default::default()
        },
    )?;
    assert_eq!(engine.style_at(&pdf, 0, 0)?.face.label(), font.label);
    assert!(engine
        .preview(&pdf, 0)?
        .items
        .iter()
        .any(|i| matches!(&i.kind,studio_pdf::Kind::Text(s) if s=="Città di Forlì")));
    Ok(())
}
