//! Menu AppKit delle famiglie, con titoli nel carattere reale e facce in sottomenu.
//! Nessuna modifica al PDF durante il tracking: il risultato viene restituito al chiamante.
use super::{descriptor, family_name, recent_faces};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{
    define_class, msg_send, sel, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{NSApplication, NSFont, NSFontAttributeName, NSMenu, NSMenuItem};
use objc2_foundation::{NSAttributedString, NSDictionary, NSPoint, NSString};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use studio_pdf::{fonts, Result, Typeface};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Choice {
    Font(Typeface),
    Search,
}

struct TargetIvars {
    choices: RefCell<Vec<Choice>>,
    selected: Cell<Option<Choice>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "StudioPDFFontMenuTarget"]
    #[thread_kind = MainThreadOnly]
    #[ivars = TargetIvars]
    struct Target;
    unsafe impl NSObjectProtocol for Target {}
    impl Target {
        #[unsafe(method(chooseFont:))]
        fn choose(&self, item: &NSMenuItem) {
            if !item.isEnabled() { return; }
            let choice = usize::try_from(item.tag()).ok()
                .and_then(|i| self.ivars().choices.borrow().get(i).copied());
            self.ivars().selected.set(choice);
        }
    }
);
impl Target {
    fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars {
            choices: RefCell::new(Vec::new()),
            selected: Cell::new(None),
        });
        // SAFETY: NSObject initializer; Rust ivars have already been initialized.
        unsafe { msg_send![super(this), init] }
    }
}

struct Family {
    name: String,
    faces: Vec<Typeface>,
}
fn available(face: Typeface) -> bool {
    match face {
        Typeface::System(id) | Typeface::Document(id) => fonts::installed()
            .get(id as usize)
            .is_some_and(|f| f.unavailable.is_none()),
        Typeface::Original(_) => false,
        _ => true,
    }
}
fn same_face(a: Typeface, b: Typeface) -> bool {
    a == b
        || matches!((a,b), (Typeface::System(x), Typeface::Document(y)) | (Typeface::Document(x), Typeface::System(y)) if x == y)
}
fn installed_families() -> Vec<Family> {
    let mut groups = BTreeMap::<String, Vec<Typeface>>::new();
    for font in fonts::installed() {
        groups
            .entry(font.family.clone())
            .or_default()
            .push(Typeface::System(font.id));
    }
    let mut groups: Vec<_> = groups
        .into_iter()
        .map(|(name, faces)| Family { name, faces })
        .collect();
    groups.sort_by_cached_key(|family| family.name.to_lowercase());
    groups
}
fn family_for(face: Typeface) -> Option<Family> {
    let faces = match face {
        Typeface::System(id) | Typeface::Document(id) => {
            let family = &fonts::installed().get(id as usize)?.family;
            fonts::installed()
                .iter()
                .filter(|f| f.family == *family)
                .map(|f| Typeface::System(f.id))
                .collect()
        }
        Typeface::Regular | Typeface::Bold | Typeface::Italic | Typeface::BoldItalic => vec![
            Typeface::Regular,
            Typeface::Bold,
            Typeface::Italic,
            Typeface::BoldItalic,
        ],
        Typeface::Times
        | Typeface::TimesBold
        | Typeface::TimesItalic
        | Typeface::TimesBoldItalic => vec![
            Typeface::Times,
            Typeface::TimesBold,
            Typeface::TimesItalic,
            Typeface::TimesBoldItalic,
        ],
        Typeface::Courier
        | Typeface::CourierBold
        | Typeface::CourierItalic
        | Typeface::CourierBoldItalic => vec![
            Typeface::Courier,
            Typeface::CourierBold,
            Typeface::CourierItalic,
            Typeface::CourierBoldItalic,
        ],
        _ => return None,
    };
    Some(Family {
        name: family_name(face).to_string(),
        faces,
    })
}
fn new_menu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    menu.setAutoenablesItems(false);
    menu.setMinimumWidth(300.);
    menu
}
fn menu_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    // SAFETY: no selector yet; all routed selectors are our retained Target method.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            None,
            &NSString::new(),
        )
    }
}
fn section(mtm: MainThreadMarker, menu: &NSMenu, title: &str) {
    let entry = menu_item(mtm, title);
    entry.setEnabled(false);
    menu.addItem(&entry);
}
fn attributed(item: &NSMenuItem, title: &str, face: Typeface) {
    // Unsupported/cloud/variable faces are never activated for an appearance preview.
    if !available(face) {
        return;
    }
    let Some(name) = descriptor(face) else { return };
    let Some(font) = NSFont::fontWithName_size(&NSString::from_str(&name), 15.) else {
        return;
    };
    if font.fontName().to_string() != name {
        return;
    }
    let object: &AnyObject = &font;
    // SAFETY: NSFontAttributeName requires an NSFont, retained by this dictionary.
    let attributes = NSDictionary::from_slices(&[unsafe { NSFontAttributeName }], &[object]);
    let string = unsafe {
        NSAttributedString::initWithString_attributes(
            NSAttributedString::alloc(),
            &NSString::from_str(title),
            Some(&attributes),
        )
    };
    item.setAttributedTitle(Some(&string));
}
fn routed(
    mtm: MainThreadMarker,
    target: &Target,
    title: &str,
    choice: Choice,
) -> Retained<NSMenuItem> {
    let entry = menu_item(mtm, title);
    let mut choices = target.ivars().choices.borrow_mut();
    let tag = choices.len();
    choices.push(choice);
    entry.setTag(tag as isize);
    // SAFETY: controller retains Target until the menu and all child items are dropped.
    unsafe {
        entry.setTarget(Some(target));
        entry.setAction(Some(sel!(chooseFont:)));
    }
    entry
}
fn style_name(face: Typeface) -> &'static str {
    match face {
        Typeface::System(id) | Typeface::Document(id) => fonts::installed()
            .get(id as usize)
            .map_or("Regular", |font| font.style.as_str()),
        _ => match (face.bold(), face.italic()) {
            (false, false) => "Regular",
            (true, false) => "Bold",
            (false, true) => "Italic",
            (true, true) => "Bold Italic",
        },
    }
}
fn add_family(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    target: &Target,
    family: &Family,
    selected: Typeface,
) {
    let representative = family
        .faces
        .iter()
        .copied()
        .find(|f| available(*f) && !f.bold() && !f.italic())
        .or_else(|| family.faces.iter().copied().find(|f| available(*f)))
        .or_else(|| family.faces.first().copied());
    let Some(representative) = representative else {
        return;
    };
    let entry = if family.faces.len() == 1 {
        routed(mtm, target, &family.name, Choice::Font(representative))
    } else {
        menu_item(mtm, &family.name)
    };
    entry.setEnabled(family.faces.iter().copied().any(available));
    entry.setState(isize::from(
        family.faces.iter().any(|f| same_face(*f, selected)),
    ));
    attributed(&entry, &family.name, representative);
    if family.faces.len() > 1 {
        let child = new_menu(mtm, &family.name);
        for face in &family.faces {
            let label = style_name(*face);
            let item = routed(mtm, target, label, Choice::Font(*face));
            item.setEnabled(available(*face));
            item.setState(isize::from(same_face(*face, selected)));
            attributed(&item, label, *face);
            if let Typeface::System(id) = face {
                if let Some(reason) = fonts::installed()
                    .get(*id as usize)
                    .and_then(|f| f.unavailable)
                {
                    item.setToolTip(Some(&NSString::from_str(reason)));
                }
            }
            child.addItem(&item);
        }
        entry.setSubmenu(Some(&child));
    }
    menu.addItem(&entry);
}
struct Controller {
    menu: Retained<NSMenu>,
    target: Retained<Target>,
}
impl Controller {
    fn new(
        mtm: MainThreadMarker,
        selected: Typeface,
        actual: Option<&str>,
        recent: &[Typeface],
    ) -> Self {
        let menu = new_menu(mtm, crate::language::tr("Tipi di carattere"));
        let target = Target::new(mtm);
        menu.addItem(&routed(
            mtm,
            &target,
            crate::language::tr("Cerca un carattere…"),
            Choice::Search,
        ));
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        if let Some(name) = actual {
            section(mtm, &menu, crate::language::tr("Nel documento"));
            if let Some(family) = family_for(Typeface::from_name(name)) {
                add_family(mtm, &menu, &target, &family, selected);
            } else {
                let item = menu_item(mtm, name);
                item.setEnabled(false);
                item.setState(1);
                menu.addItem(&item);
            }
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        if !recent.is_empty() {
            section(mtm, &menu, crate::language::tr("Tipi di carattere recenti"));
            let mut shown = Vec::new();
            for face in recent {
                if let Some(family) = family_for(*face) {
                    if !shown.contains(&family.name) {
                        shown.push(family.name.clone());
                        add_family(mtm, &menu, &target, &family, selected);
                    }
                }
            }
            menu.addItem(&NSMenuItem::separatorItem(mtm));
        }
        section(mtm, &menu, crate::language::tr("Tutti i tipi di carattere"));
        for family in installed_families() {
            add_family(mtm, &menu, &target, &family, selected);
        }
        menu.addItem(&NSMenuItem::separatorItem(mtm));
        section(mtm, &menu, crate::language::tr("Caratteri standard PDF"));
        for face in [Typeface::Regular, Typeface::Times, Typeface::Courier] {
            if let Some(family) = family_for(face) {
                add_family(mtm, &menu, &target, &family, selected);
            }
        }
        Self { menu, target }
    }
}

pub(super) fn popup(
    face: Typeface,
    actual: Option<&str>,
    anchor: [f32; 2],
) -> Result<Option<Choice>> {
    let mtm =
        MainThreadMarker::new().ok_or("Il selettore dei font richiede il thread principale.")?;
    let controller = Controller::new(mtm, face, actual, &recent_faces());
    let window = crate::apple::document_window().ok_or("Finestra non disponibile.")?;
    let view = window.contentView().ok_or("Vista non disponibile.")?;
    let y = if view.isFlipped() {
        f64::from(anchor[1])
    } else {
        view.bounds().size.height - f64::from(anchor[1])
    };
    controller.menu.popUpMenuPositioningItem_atLocation_inView(
        None,
        NSPoint::new(f64::from(anchor[0]), y),
        Some(&view),
    );
    Ok(controller.target.ivars().selected.get())
}

pub(super) fn probe() -> Result<String> {
    let mtm = MainThreadMarker::new().ok_or("Probe font sul thread principale.")?;
    NSApplication::sharedApplication(mtm);
    let face = fonts::installed()
        .iter()
        .find(|f| f.family == "Arial" && !f.bold && !f.italic && f.unavailable.is_none())
        .or_else(|| fonts::installed().iter().find(|f| f.unavailable.is_none()))
        .map(|f| Typeface::System(f.id))
        .ok_or("Font campione assente")?;
    let controller = Controller::new(mtm, face, Some(face.label()), &[face]);
    let items = controller.menu.itemArray();
    if !items
        .iter()
        .any(|item| item.title().to_string() == crate::language::tr("Tipi di carattere recenti"))
    {
        return Err("Sezione recenti assente".into());
    }
    let family = items
        .iter()
        .find(|item| item.title().to_string() == family_name(face))
        .ok_or("Famiglia assente")?;
    if family.attributedTitle().is_none() || family.state() != 1 {
        return Err("Anteprima o selezione famiglia assente".into());
    }
    let child = family.submenu().ok_or("Sottomenu stili assente")?;
    let leaf = child
        .itemArray()
        .iter()
        .find(|item| item.state() == 1)
        .ok_or("Stile selezionato assente")?;
    let title = leaf.attributedTitle().ok_or("Anteprima stile assente")?;
    // SAFETY: the title is nonempty and a null optional range pointer is allowed.
    let attribute = unsafe {
        title.attribute_atIndex_effectiveRange(NSFontAttributeName, 0, std::ptr::null_mut())
    }
    .ok_or("Attributo NSFont assente")?;
    let actual_font = attribute
        .downcast::<NSFont>()
        .map_err(|_| "Attributo carattere non valido")?;
    if Some(actual_font.fontName().to_string()) != descriptor(face) {
        return Err("L’anteprima non usa la faccia selezionata".into());
    }
    // SAFETY: this live item has the retained target's own action selector.
    let _: () = unsafe { msg_send![&*controller.target, chooseFont: &*leaf] };
    if controller.target.ivars().selected.get() != Some(Choice::Font(face)) {
        return Err("Scelta del font non instradata".into());
    }
    Ok(
        studio_pdf::localized!("{} famiglie, titoli nei font reali, recenti, sottomenu e scelta verificati" => "Verified {} families, font previews, recent fonts, submenus and selection",
            installed_families().len()
        ),
    )
}
