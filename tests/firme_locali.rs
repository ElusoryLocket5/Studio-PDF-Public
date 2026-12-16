use studio_pdf::{
    esign::{self, Contact, Profile, Store},
    Result,
};
#[test]
fn pacchetto_richiesta_conserva_pdf_e_rifiuta_manomissioni() -> Result<()> {
    let pdf = include_bytes!("../output/pdf/B-destinazione.pdf");
    let recipients = vec![Contact {
        name: "Mario Prova".into(),
        email: "mario@example.test".into(),
    }];
    let (mut package, request) = esign::package(
        pdf,
        "Da firmare",
        "Controllare le due pagine",
        &recipients,
        true,
    )?;
    let (imported, bytes) = esign::import_package(&package)?;
    assert_eq!(request.id, imported.id);
    assert_eq!(&*bytes, &pdf[..]);
    assert!(imported.ordered);
    assert_eq!(imported.state, "Ricevuta localmente");
    let index = package.windows(5).position(|w| w == b"%PDF-").unwrap();
    package[index + 5] ^= 1;
    assert!(esign::import_package(&package).is_err());
    Ok(())
}
#[test]
fn firma_disegnata_rifiuta_coordinate_non_valide() {
    let profile = Profile {
        name: "Firma Prova".into(),
        mode: 1,
        strokes: vec![vec![[f32::NAN, 0.]]],
        ..Default::default()
    };
    assert!(profile.validate().is_err());
}
#[test]
fn firmatari_e_profilo_persistono_senza_invio() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "studio-firme-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let mut store = Store {
        profile: Profile {
            name: "Firma Prova".into(),
            initials: "FP".into(),
            image: vec![255; 4 * 1024 * 1024],
            ..Default::default()
        },
        ..Default::default()
    };
    store.contacts.push(Contact {
        name: "Destinatario Prova".into(),
        email: "persona@example.test".into(),
    });
    store.save(&root)?;
    store.profile.initials = "PV".into();
    store.save(&root)?;
    let restored = Store::load(&root)?;
    assert_eq!(restored.profile.initials, "PV");
    assert_eq!(restored.profile.image.len(), 4 * 1024 * 1024);
    assert_eq!(restored.contacts[0].email, "persona@example.test");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(root.join("firme.json"))?
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    std::fs::remove_dir_all(root)?;
    Ok(())
}
#[test]
fn pacchetto_non_accetta_destinatari_incompleti() {
    assert!(esign::package(b"%PDF-1.7", "Titolo", "", &[Contact::default()], false).is_err());
}
