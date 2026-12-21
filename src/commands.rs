use super::*;
pub(super) mod batch;
use std::io::{Cursor, Write};
use studio_pdf::{PageOp as Op, SignatureFieldEdit};
pub(super) const PAGE_TURNS: [(&str, &str, Op); 3] = [
    ("Ruota a sinistra di 90°", "rotpage-left", Op::RotateLeft),
    ("Ruota a destra di 90°", "rotpage", Op::Rotate),
    ("Ruota di 180°", "rotpage-half", Op::RotateHalf),
];

pub(super) fn page_rotation(cmd: &str) -> Option<Op> {
    PAGE_TURNS.iter().find(|(_, id, _)| *id == cmd).map(|p| p.2)
}

pub(super) fn page_rotated() -> String {
    studio_pdf::localized!("Pagina ruotata. Salva il PDF per mantenere la modifica." => "Page rotated. Save the PDF to keep this change.")
}

impl Studio {
    pub(super) fn can_rotate_page(&self) -> bool {
        !self.ui.empty
            && !self.ui.home
            && !self.ui.compare
            && !self.opening_busy()
            && self
                .view
                .as_ref()
                .is_some_and(|v| v.pages_editable && !v.read_only)
            && !self.current().locked
    }
}

pub(super) fn store(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
fn clean_stem(raw: &str) -> String {
    let mut name = String::new();
    for c in raw.trim_matches([' ', '.']).chars() {
        if name.len() + c.len_utf8() > 150 {
            break;
        }
        name.push(
            if c.is_alphanumeric() || matches!(c, '-' | '_' | ' ' | '(' | ')') {
                c
            } else {
                '_'
            },
        );
    }
    let stem = name.trim();
    if stem.is_empty() {
        "Documento".to_owned()
    } else {
        stem.into()
    }
}

fn attachment_extension(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "pdf"
            | "png"
            | "jpeg"
            | "jpg"
            | "csv"
            | "json"
            | "xml"
            | "zip"
            | "xlsx"
            | "docx"
            | "pptx"
            | "bin"
    )
}
fn attachment_name(raw: &str) -> String {
    let name = raw.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let (stem, ext) = name.rsplit_once('.').unwrap_or((name, "bin"));
    let ext = ext.to_ascii_lowercase();
    let ext = if attachment_extension(&ext) {
        ext.as_str()
    } else {
        "bin"
    };
    format!("{}.{ext}", clean_stem(stem))
}

#[cfg(target_os = "macos")]
fn quarantine(file: &fs::File) -> Result<()> {
    use std::{
        os::fd::AsRawFd,
        time::{SystemTime, UNIX_EPOCH},
    };
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let value = format!("0083;{stamp:08x};Studio PDF;");
    let key = c"com.apple.quarantine";
    let mut check = [0u8; 128];
    // SAFETY: the exclusively created file stays open and both buffers live
    // through the synchronous fd operations. Never follow a user-supplied path.
    let set = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            key.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
            libc::XATTR_CREATE,
        )
    };
    if set != 0 {
        return Err(crate::language::tr(
            "Impossibile impostare la quarantena macOS. Allegato non estratto.",
        )
        .into());
    }
    let n = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            key.as_ptr(),
            check.as_mut_ptr().cast(),
            check.len(),
            0,
            0,
        )
    };
    if n != value.len() as isize || &check[..value.len()] != value.as_bytes() {
        return Err(crate::language::tr(
            "Quarantena macOS non verificabile. Allegato non estratto.",
        )
        .into());
    }
    Ok(())
}
#[cfg(not(target_os = "macos"))]
fn quarantine(_file: &fs::File) -> Result<()> {
    Ok(())
}

fn store_attachment(path: &Path, data: &[u8]) -> Result<()> {
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or(crate::language::tr("Nome allegato non valido."))?;
    let (stem, ext) = name.rsplit_once('.').ok_or(crate::language::tr(
        "Indica un’estensione, ad esempio .bin.",
    ))?;
    if stem.is_empty() || stem.starts_with('.') || stem.trim()!=stem || !attachment_extension(&ext.to_ascii_lowercase()) || name.chars().any(|c|c.is_control()||matches!(c,'\\'|':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{200e}'|'\u{200f}')){
        return Err(crate::language::tr("Scegli un nome semplice e un’estensione sicura, ad esempio .bin.").into());
    }
    crate::saving::write_prepared(path, data, None, quarantine)
}

fn png(path: &Path, img: &DynamicImage) -> Result<()> {
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ::image::ImageFormat::Png)?;
    store(path, buf.get_ref())
}
pub(super) fn image_source() -> Result<Option<(DynamicImage, studio_pdf::image_layout::ImageInfo)>>
{
    use std::io::Read;
    #[cfg(target_os = "macos")]
    let extensions = ["png", "jpg", "jpeg", "heic", "heif"];
    #[cfg(not(target_os = "macos"))]
    let extensions = ["png", "jpg", "jpeg"];
    if let Some(path) = rfd::FileDialog::new()
        .add_filter(crate::language::tr("Immagine"), &extensions)
        .pick_file()
    {
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(64 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)?;
        #[cfg(target_os = "macos")]
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("heic") || ext.eq_ignore_ascii_case("heif"))
        {
            let image = continuity::heif_from_file(&bytes)?;
            let info = studio_pdf::image_layout::ImageInfo::from_image(&image);
            return Ok(Some((image, info)));
        }
        Ok(Some(studio_pdf::image_layout::decode(&bytes)?))
    } else {
        Ok(None)
    }
}
// Ripetiamo solo i gesti di inserimento espliciti. Firma, importazioni,
// ritaglio e comandi applicati alla selezione restano operazioni singole.
pub(super) fn repeatable(tool: &str) -> bool {
    matches!(
        tool,
        "text"
            | "select"
            | "snapshot"
            | "url"
            | "note"
            | "free"
            | "stamp"
            | "ink"
            | "line"
            | "oval"
            | "highlight"
            | "strike"
            | "underline"
            | "white"
            | "redact"
            | "quick-symbol"
            | "check"
            | "field"
            | "combo"
            | "list"
            | "radio"
            | "button"
    )
}

impl Studio {
    pub(super) fn pending_placement(&self) -> bool {
        !self.ui.draw.is_empty() && !repeatable(self.ui.draw)
    }

    pub(super) fn reset_page(&mut self) {
        self.ui.mix.clear();
        self.ui.explicit_multi = false;
        self.ui.graphic = None;
        self.ui.zoom_anchor = None;
        self.ui.image_edit = None;
        self.ui.img_info = None;
        self.ui.signature_widget = None;
        self.ui.signature = None;
        self.ui.signature_preview = None;
        self.selected = None;
        self.edit = None;
        self.drag_start = None;
        self.ui.bookmarks = None;
        self.ui.attachments = None;
        // A page switch keeps the same immutable snapshot. Editing, undo,
        // closing and loading a different snapshot invalidate the cache.
        let source = self
            .view
            .as_ref()
            .map(|_| self.current().history.current().clone());
        self.ui.thumbs.reset(source.as_ref());
        self.ui
            .page_cache
            .bind(self.docs.get(self.active).filter(|_| source.is_some()));
        // Una nuova revisione conserva la disposizione ma invalida le anteprime.
        if self.ui.layout_document == Some(self.current().id) {
            if let Err(e) = self.ui.continuous.rebind(
                &self.engine,
                &self.ui.page_cache.reader,
                source.as_ref(),
                self.ui.upright,
            ) {
                self.ui.continuous = Default::default();
                self.status = e.to_string();
                self.error = true;
            }
        } else {
            self.ui.continuous.reset(source.as_ref());
            self.ui.spread = Default::default();
            self.ui.layout_document = Some(self.current().id);
            self.start_spread();
        }
        self.ui.partner = None;
        self.ui.draw = "";
        self.ui.selected_text = None;
        self.ui.points.clear();
        self.ui.hit_index = None;
        self.ui.hits.clear();
        self.ui.goto = (self.current().page + 1).to_string();
        self.ui.angle = 0;
    }
    pub(super) fn remember(&mut self, path: PathBuf) {
        self.ui.recent.retain(|p| p != &path);
        self.ui.recent.insert(0, path);
        self.ui.recent.truncate(10);
    }
    pub(super) fn merge_selected(&mut self, ctx: &Context, files: &[PathBuf]) -> Result<()> {
        let Some((first, rest)) = files.split_first() else {
            return Ok(());
        };
        let mut data = opening::read_pdf(first)?;
        for path in rest {
            data = self.engine.import_pages(
                &data,
                &opening::read_pdf(path)?,
                self.engine.page_count(&data)?,
                false,
            )?;
        }
        self.open_generated(ctx, crate::language::tr("Unione"), data)
    }

    pub(super) fn open_generated(
        &mut self,
        ctx: &Context,
        name: &str,
        bytes: Snapshot,
    ) -> Result<()> {
        // Derived documents have no file on disk, even when their history
        // has no edits yet. Include them in save prompts and crash recovery.
        self.open_doc(ctx, name, bytes)?;
        self.docs[self.active].needs_save = true;
        self.recovery_changed();
        Ok(())
    }

    pub(super) fn open_doc(&mut self, ctx: &Context, name: &str, bytes: Snapshot) -> Result<()> {
        let doc = Document::new(name, bytes);
        let view = View::load(ctx, &self.engine, &doc)?;
        self.adopt_document(doc, view);
        Ok(())
    }

    pub(super) fn adopt_document(&mut self, doc: Document, view: View) {
        if self.ui.empty {
            self.docs.clear();
        }
        self.active = self.docs.len();
        self.docs.push(doc);
        self.ui.empty = false;
        self.ui.home = false;
        self.ui.menu = false;
        self.view = Some(view);
        self.reset_page();
        self.ui.facing = false;
        self.ui.continuous = Default::default();
        self.ui.compare = false;
        self.ui.search_open = false;
        self.status.clear();
        self.error = false;
    }
    pub(super) fn search(&mut self, ctx: &Context) -> Result<()> {
        self.ui.search_open = true;
        self.ui.hits = self
            .engine
            .find(self.current().history.current(), &self.ui.query)?;
        self.ui.hit_index = None;
        if self.ui.hits.is_empty() {
            self.status = crate::language::tr("Nessuna corrispondenza.").into();
            return Ok(());
        }
        self.goto_hit(ctx, 1)
    }
    pub(super) fn goto_hit(&mut self, ctx: &Context, step: i32) -> Result<()> {
        let hits = std::mem::take(&mut self.ui.hits);
        if hits.is_empty() {
            return Ok(());
        }
        let n = hits.len() as i32;
        let j = (self.ui.hit_index.map_or(0, |i| i as i32 + step)).rem_euclid(n) as usize;
        self.refresh(ctx, self.active, hits[j].page)?;
        self.ui.hits = hits;
        self.ui.hit_index = Some(j);
        self.ui.home = false;
        Ok(())
    }
    fn op(&mut self, ctx: &Context, op: Op) -> Result<()> {
        let d = self.current();
        let next = self.engine.page_op(d.history.current(), d.page, op)?;
        let n = self.view.as_ref().map_or(1, |v| v.pages);
        let target = match op {
            Op::Blank => d.page + 1,
            Op::Move(k) => k,
            Op::Reverse => n - 1 - d.page,
            _ => d.page,
        };
        self.change(ctx, next, crate::language::tr("Pagina aggiornata."))?;
        if self.current().page != target {
            self.refresh(ctx, self.active, target)?;
        }
        Ok(())
    }
    fn ask(&mut self, code: &'static str, title: &str, default: &str) {
        self.ui.dialog = Some(Dialog::new(code, title, default));
    }
    pub(super) fn begin(&mut self, cmd: &'static str) {
        self.ui.mix.clear();
        self.ui.graphic = None;
        self.ui.explicit_multi = false;
        self.ui.signature_widget = None;
        self.selected = None;
        self.ui.points.clear();
        self.ui.draw = cmd;
        if !matches!(
            cmd,
            "quick-place" | "quick-text-place" | "quick-symbol" | "esignplace"
        ) {
            self.ui.signature = None;
            self.ui.signature_preview = None;
        }
        self.ui.angle = 0;
        self.modify = true;
        self.status = catalog::help(cmd).into();
    }
    pub(super) fn command(&mut self, ctx: &Context, c: &'static str) -> Result<()> {
        if self.ui.empty && !Action::Cmd(c).available_on_empty_home() {
            return Ok(());
        }
        if let Some(op) = page_rotation(c) {
            if !self.can_rotate_page() {
                return Err(studio_pdf::localized!("Questa pagina non è modificabile." => "This page cannot be edited.").into());
            }
            // A temporary upright view must not mask a successful PDF edit.
            let upright = std::mem::take(&mut self.ui.upright);
            if let Err(error) = self.op(ctx, op) {
                self.ui.upright = upright;
                return Err(error);
            }
            self.status = page_rotated();
            return Ok(());
        }
        if let Some(i) = self.ui.signature_widget {
            match c {
                "delete" => return self.change_signature_field(ctx, SignatureFieldEdit::Remove),
                "ink-grow" | "ink-shrink" => {
                    let field = self.signature_field(i)?;
                    if !field.ink_signature {
                        return Err(crate::language::tr("Seleziona la firma grafica.").into());
                    }
                    let view = self.view.as_ref().unwrap();
                    let bounds = view.logical_points();
                    let [l, b, r, t] = field.rect;
                    let scale = if c == "ink-grow" { 1.1 } else { 1. / 1.1 };
                    let w = (r - l) * scale;
                    let h = (t - b) * scale;
                    if w > bounds.x || h > bounds.y {
                        return Err(crate::language::tr(
                            "La firma supererebbe i bordi della pagina.",
                        )
                        .into());
                    }
                    let x =
                        ((l + r - w) * 0.5).clamp(view.origin.x, view.origin.x + (bounds.x - w));
                    let y =
                        ((b + t - h) * 0.5).clamp(view.origin.y, view.origin.y + (bounds.y - h));
                    return self.change_signature_field(
                        ctx,
                        SignatureFieldEdit::Place([x, y, x + w, y + h]),
                    );
                }
                "rename-sigfield" => {
                    let field = self.signature_field(i)?;
                    if !field.empty_signature {
                        return Err(crate::language::tr(
                            "Solo i campi firma vuoti possono essere rinominati.",
                        )
                        .into());
                    }
                    let mut dialog =
                        Dialog::new(c, crate::language::tr("Rinomina campo firma"), &field.name);
                    dialog.field = Some(field.clone());
                    self.ui.dialog = Some(dialog);
                    return Ok(());
                }
                _ => {}
            }
        }
        if let Some(panel) = &self.ui.graphic {
            match c {
                "delete" => return self.update_graphic(ctx, panel.index, GraphicEdit::Remove),
                "editgraphic" | "imageproperties" => return self.open_photo_editor(ctx),
                _ => {}
            }
        }
        if c == "batch" {
            self.ask("batch", crate::language::tr("In lotto"), "");
            return Ok(());
        }
        if c == "compare" || c.starts_with("review_") {
            return self.review_action(ctx, c);
        }
        if c == "versions" {
            return self.show_versions();
        }
        #[cfg(target_os = "macos")]
        if c == "sharepicker" {
            return sharing::show(self);
        }
        if c == "settings" {
            self.ui.settings_open = true;
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if matches!(c, "updates" | "updateaccess") {
            updates::sync(false)?;
            return if c == "updates" {
                updates::check()
            } else {
                updates::settings()
            };
        }
        if c == "imageproperties" {
            if self.selected.as_ref().is_none_or(|s| {
                s.count() != 1
                    || self
                        .view
                        .as_ref()
                        .is_none_or(|v| !matches!(v.items[s.indices()[0]].kind, Kind::Image))
            }) {
                return Err(crate::language::tr("Seleziona un’immagine.").into());
            }
            self.prepare_image_editor()?;
            let editor = self
                .ui
                .image_edit
                .as_mut()
                .ok_or(crate::language::tr("Seleziona un’immagine."))?;
            editor.open = true;
            return Ok(());
        }
        if matches!(
            c,
            "quick-check"
                | "quick-cross"
                | "quick-ink"
                | "signed-copy"
                | "next-field"
                | "prev-field"
        ) {
            return self.fill_tool(ctx, c);
        }
        if matches!(c, "smart-fill" | "smart-suggest" | "smart-back") {
            return self.smart_command(c);
        }
        if self.special_command(ctx, c)? {
            return Ok(());
        }
        let d = self.current();
        let page = d.page;
        let bytes = d.history.current().clone();
        let n = self.view.as_ref().map_or(1, |v| v.pages);
        let view_only = self.view.as_ref().is_none_or(|v| v.read_only);
        self.ui.menu = false;
        match c {
            "character" => {
                if view_only {
                    return Err(crate::language::tr("Il documento è in sola lettura.").into());
                }
                if self.edit.is_none() {
                    if let Some(selection) = &self.selected {
                        if !self.view.as_ref().is_some_and(|v| v.text_row(selection)) {
                            return Err(crate::language::tr(
                                "Seleziona una riga di testo per modificarne il carattere.",
                            )
                            .into());
                        }
                        self.action(ctx, Action::Pick(selection.indices()[0], true))?;
                    }
                }
                self.ui.tab = 3;
                self.ui.home = false;
                if self.ui.draw != "text" {
                    self.ui.draw = "";
                }
                self.modify = true;
                font_picker::open_search(ctx);
            }
            #[cfg(target_os = "macos")]
            "print" => {
                self.status = if apple::print(&bytes)? {
                    crate::language::tr("Operazione di stampa completata.")
                } else {
                    crate::language::tr("Stampa annullata o non riuscita.")
                }
                .into();
            }
            #[cfg(target_os = "macos")]
            "spell" => {
                let mut dialog = Dialog::new(
                    c,
                    crate::language::tr("Controllo ortografico della pagina"),
                    "",
                );
                dialog.spelling = apple::spelling(
                    &self
                        .view
                        .as_ref()
                        .ok_or(crate::language::tr("Pagina assente."))?
                        .items,
                )?;
                self.ui.dialog = Some(dialog);
            }
            #[cfg(target_os = "macos")]
            "read" => {
                if let Some(mut speaker) = self.ui.speech.take() {
                    if !speaker.finished() {
                        self.status = crate::language::tr("Lettura interrotta.").into();
                        return Ok(());
                    }
                }
                let text = self.engine.readable_text(&bytes, page)?;
                if text.trim().is_empty() {
                    return Err(crate::language::tr("Nessun testo leggibile sulla pagina.").into());
                }
                self.ui.speech = Some(vision::Speech::start(text)?);
                self.status =
                    crate::language::tr("Lettura in corso. Premi di nuovo per interrompere.")
                        .into();
            }
            #[cfg(target_os = "macos")]
            "ocrsettings" | "ocr" | "ocrimage" | "ocrselected" => {
                let mut dialog = Dialog::new(
                    c,
                    if c == "ocrsettings" {
                        crate::language::tr("Opzioni OCR")
                    } else {
                        crate::language::tr("Riconoscimento testo")
                    },
                    "",
                );
                dialog.extra.recognition = vision::Options::new(self.ui.ocr_prefs, n);
                self.ui.dialog = Some(dialog);
            }
            "docx" | "xlsx" | "pptx" => {
                use studio_pdf::Office;
                if self.ui.home {
                    return open_events::select_pdf(open_events::Picker::Convert(c));
                }
                if c == "docx" {
                    self.ask("wordformat", crate::language::tr("PDF a Word"), "");
                    return Ok(());
                }
                if c == "pptx" {
                    self.ask("pptxformat", crate::language::tr("PDF a PowerPoint"), "");
                    return Ok(());
                }
                let format = Office::Excel;
                let filename = format!("{}.{}", self.current().name, c);
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(catalog::help(c))
                    .set_file_name(filename)
                    .add_filter("Office", &[c])
                    .save_file()
                {
                    let content = self
                        .engine
                        .office(self.current().history.current(), format)?;
                    saving::write_copy(&path, &content)?;
                    self.status = if crate::language::english() {
                        format!("Export to {c} completed.")
                    } else {
                        format!("Esportazione {c} completata.")
                    };
                }
            }
            "examples" => {
                self.open_doc(
                    ctx,
                    "A-origine",
                    Arc::from(&include_bytes!("../output/pdf/A-origine.pdf")[..]),
                )?;
                self.open_doc(
                    ctx,
                    "B-destinazione",
                    Arc::from(&include_bytes!("../output/pdf/B-destinazione.pdf")[..]),
                )?;
                self.ui.tab = 3;
                self.modify = true;
            }
            "new" => {
                let data = self.engine.blank()?;
                self.open_doc(ctx, crate::language::tr("Senza titolo"), data)?;
                self.ui.tab = 3;
                self.modify = true;
            }
            "help" => self.ask("help", crate::language::tr("Studio PDF · Guida rapida"), ""),
            "convert" => {
                if let Some((img, info)) = image_source()? {
                    self.open_doc(ctx, crate::language::tr("Immagine"), self.engine.blank()?)?;
                    self.insert_image(ctx, &img, info)?;
                    self.docs[self.active].needs_save = true;
                }
            }
            "mergehome" => open_events::select_pdf(open_events::Picker::Merge)?,
            "clipboard" => {
                let sel = self
                    .clip
                    .as_ref()
                    .ok_or(crate::language::tr("Copia prima oggetti da un documento."))?;
                let result = self.engine.paste(
                    &self.engine.blank()?,
                    0,
                    sel,
                    studio_pdf::Offset { x: 0., y: 0. },
                )?;
                self.open_generated(ctx, crate::language::tr("Appunti"), result)?;
            }
            "find-replace" => self.start_replace()?,
            "find-commit" => self.commit_replace(ctx)?,
            "search" => {
                self.ui.focus_search = true;
                self.ui.search_open = true;
                self.ui.home = false;
            }
            "sidebar" => {
                self.ui.sidebar = !self.ui.sidebar;
                self.ui.bookmarks_open = false;
            }
            "bookmarks" => {
                self.ui.bookmarks_open = !self.ui.bookmarks_open;
                self.ui.sidebar = false;
            }
            "bookmark-add" => self.ask(
                "bookmark-add",
                crate::language::tr("Nuovo segnalibro"),
                &if crate::language::english() {
                    format!("Page {}", page + 1)
                } else {
                    format!("Pagina {}", page + 1)
                },
            ),
            "properties" => self.ui.properties = !self.ui.properties,
            "full" => ctx.send_viewport_cmd(ViewportCommand::Fullscreen(
                !ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)),
            )),
            "fit" | "width" | "actual" => {
                self.ui.width_fit = c == "width";
                self.zoom = if c == "actual" { 1. } else { 0. };
            }
            "outside-next" => self.select_outside(ctx)?,
            "outside-return" => self.return_outside(ctx)?,
            "upright" => {
                let upright = !self.ui.upright;
                if let Some(flow) = self.ui.continuous.flow {
                    let name = if flow == continuous::Flow::Vertical {
                        "continuous-vertical"
                    } else {
                        "continuous-horizontal"
                    };
                    self.ui.continuous = continuous::Reader::new(
                        &self.engine,
                        &self.ui.page_cache.reader,
                        &bytes,
                        name,
                        upright,
                    )?;
                }
                self.ui.upright = upright;
                self.ui.angle = 0;
                self.ui.partner = None;
                self.drag_start = None;
                self.ui.points.clear();
                self.status = if upright {
                    crate::language::tr("Pagine raddrizzate solo nella vista. Il PDF conserva le rotazioni originali.")
                } else {
                    crate::language::tr("Orientamento originale del PDF.")
                }
                .into();
            }
            "continuous-vertical" | "continuous-horizontal" => {
                let reader = continuous::Reader::new(
                    &self.engine,
                    &self.ui.page_cache.reader,
                    &bytes,
                    c,
                    self.ui.upright,
                )?;
                self.ui.home = false;
                self.ui.angle = 0;
                self.ui.facing = false;
                self.ui.compare = false;
                self.ui.partner = None;
                self.ui.compare_with = None;
                self.ui.continuous = reader;
            }
            "single" | "spread" => {
                if c == "spread" && n < 2 {
                    return Err(
                        crate::language::tr("Serve un documento di almeno due pagine.").into(),
                    );
                }
                self.ui.home = false;
                self.ui.angle = 0;
                self.ui.continuous = Default::default();
                self.ui.facing = c == "spread";
                self.start_spread();
                self.ui.compare = false;
                self.ui.compare_with = None;
                self.ui.partner = None;
                self.zoom = 0.;
                self.ui.width_fit = false;
            }
            "rotate" => {
                self.ui.angle = (self.ui.angle + 1) % 4;
                self.ui.signature_widget = None;
                self.selected = None;
                self.ui.draw = "";
            }
            "cropimage" => {
                // Il ritaglio rapido lavora in coordinate di pagina e rigenera
                // il contenuto. Per una cornice esistente usa i pixel originali.
                let framed = self
                    .selected
                    .as_ref()
                    .filter(|s| s.count() == 1)
                    .and_then(|s| self.view.as_ref()?.items.get(s.indices()[0]))
                    .is_some_and(|item| item.photo_form || item.photo_clipped);
                if framed {
                    return self.action(ctx, Action::PhotoOpen);
                }
                self.ui.draw = c;
                self.status = crate::language::tr(
                    "Traccia sulla foto il riquadro da conservare. Esc annulla.",
                )
                .into();
            }
            "select-all-text" if self.ui.draw == "select" => {
                if let Some(selected) = &mut self.ui.selected_text {
                    selected.all();
                }
            }
            "snapshot" | "select" => {
                if c == "select" {
                    self.ui.selected_text = Some(self.engine.selectable_text(&bytes, page)?);
                }
                self.ui.angle = 0;
                self.ui.draw = c;
                self.ui.mix.clear();
                self.ui.graphic = None;
                self.ui.signature_widget = None;
                self.selected = None;
                self.status = catalog::help(c).into();
            }
            "grid" => self.ui.grid = !self.ui.grid,
            "ruler" => self.ui.rulers = !self.ui.rulers,
            "fields" => self.ui.fields = !self.ui.fields,
            "format" => {
                let sel = self
                    .selected
                    .as_ref()
                    .ok_or(crate::language::tr("Seleziona un testo."))?;
                self.ui.style = self.engine.style_at(&bytes, page, sel.indices()[0])?;
                self.begin("text");
            }
            "group-objects" | "ungroup-objects" => {
                return self.set_group(ctx, c == "group-objects")
            }
            "order-front" | "order-forward" | "order-backward" | "order-back" => {
                if view_only || !self.modify {
                    return Err(crate::language::tr("Pagina in sola lettura.").into());
                }
                let sel = self
                    .selected
                    .as_ref()
                    .ok_or(crate::language::tr("Seleziona gli oggetti."))?;
                use studio_pdf::LayerOrder;
                let order = match c {
                    "order-front" => LayerOrder::Front,
                    "order-forward" => LayerOrder::Forward,
                    "order-backward" => LayerOrder::Backward,
                    _ => LayerOrder::Back,
                };
                let result = self.engine.order_objects(&bytes, sel, order)?;
                let doc = self.current().id;
                let editors = self
                    .ui
                    .image_editors
                    .clone()
                    .into_iter()
                    .filter_map(|((id, p, i), mut editor)| {
                        let j = if (id, p) == (doc, page) {
                            *result.positions.get(i)?
                        } else {
                            i
                        };
                        editor.object = j;
                        Some(((id, p, j), editor))
                    })
                    .collect();
                self.change(
                    ctx,
                    result.snapshot,
                    crate::language::tr("Ordine degli oggetti aggiornato."),
                )?;
                self.selected = Some(result.selection);
                self.ui.image_editors = editors;
            }
            "delete" | "cut" => {
                let sel = self
                    .selected
                    .as_ref()
                    .ok_or(crate::language::tr("Seleziona gli oggetti da rimuovere."))?;
                let result = self.engine.remove(&bytes, sel)?;
                if c == "cut" {
                    self.clip = Some(sel.clone());
                }
                self.change(ctx, result, crate::language::tr("Oggetti rimossi."))?;
            }
            "deletepage" => self.ask(c, crate::language::tr("Rimuovere la pagina corrente?"), ""),
            "reverse" => self.op(ctx, Op::Reverse)?,
            "restore" => self.op(ctx, Op::Restore)?,
            "addblank" => self.op(ctx, Op::Blank)?,
            "insert" => self.ask(
                c,
                crate::language::tr("Inserimento dopo la pagina corrente"),
                "",
            ),
            "move" => self.ask(
                c,
                crate::language::tr("Muovi alla posizione"),
                &(page + 1).to_string(),
            ),
            "size" => {
                let mut ask = Dialog::new(
                    c,
                    crate::language::tr("Dimensione del foglio in punti"),
                    "595",
                );
                ask.text2 = "842".into();
                self.ui.dialog = Some(ask);
            }
            "margin" => self.ask(
                c,
                crate::language::tr("Margine visibile su ogni lato in punti"),
                "24",
            ),
            "background" => self.ask(c, crate::language::tr("Sfondo della pagina"), ""),
            "extract" => {
                let mut dialog = Dialog::new(
                    c,
                    crate::language::tr("Estrai intervallo di pagine"),
                    &(page + 1).to_string(),
                );
                dialog.text2 = (page + 1).to_string();
                self.ui.dialog = Some(dialog);
            }
            "split" => self.ask(
                c,
                crate::language::tr("Dividi il PDF"),
                &(page + 1).min((n - 1).max(1)).to_string(),
            ),
            "merge" | "fromfile" | "replace" => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("PDF", &["pdf"])
                    .pick_file()
                {
                    let pos = if c == "merge" {
                        n
                    } else if c == "replace" {
                        page
                    } else {
                        page + 1
                    };
                    let data =
                        self.engine
                            .import_pages(&bytes, &fs::read(&path)?, pos, c == "replace")?;
                    self.change(ctx, data, crate::language::tr("Pagine importate."))?;
                    self.refresh(ctx, self.active, pos)?;
                }
            }
            "compress" => {
                let result = self.engine.page_op(&bytes, page, Op::Compress)?;
                if result.len() < bytes.len() {
                    let size = result.len();
                    self.change(
                        ctx,
                        result,
                        &if crate::language::english() {
                            format!("From {} to {size} bytes.", bytes.len())
                        } else {
                            format!("Da {} a {size} byte.", bytes.len())
                        },
                    )?;
                } else {
                    self.status = crate::language::tr(
                        "La compressione non riduce questo file. Documento invariato.",
                    )
                    .into();
                }
            }
            "metadata" => self.ask(
                c,
                crate::language::tr("Rimuovere i metadati Info e XMP?"),
                "",
            ),
            "unmark" => self.ask(c, crate::language::tr("Rimuovi contrassegni pagina"), "all"),
            "png" => {
                self.engine.check_extraction(&bytes)?;
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(format!("Pagina-{}.png", page + 1))
                    .add_filter("PNG", &["png"])
                    .save_file()
                {
                    png(
                        &path,
                        &DynamicImage::ImageRgba8(self.engine.render_page(&bytes, page, 2200)?),
                    )?;
                    self.status = crate::language::tr("Pagina esportata come immagine PNG.").into();
                }
            }
            "images" => {
                let imgs = self.engine.images(&bytes, page)?;
                if imgs.is_empty() {
                    return Err(
                        crate::language::tr("Nessuna immagine nella pagina corrente.").into(),
                    );
                }
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    let dir = folder.join(
                        studio_pdf::localized!("Immagini pagina {}" => "Page {} Images", page + 1),
                    );
                    fs::create_dir(&dir)?;
                    for (i, img) in imgs.iter().enumerate() {
                        png(&dir.join(format!("Immagine-{}.png", i + 1)), img)?;
                    }
                    self.status = if crate::language::english() {
                        format!("PNG images exported to {}", dir.display())
                    } else {
                        format!("Immagini esportate in PNG nella cartella {}", dir.display())
                    };
                }
            }
            "data" | "comments" => {
                let text = self.engine.export_entries(&bytes, c == "data")?;
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(if c == "data" {
                        "Campi.tsv"
                    } else {
                        "Commenti.tsv"
                    })
                    .save_file()
                {
                    store(&path, text.as_bytes())?;
                    self.status = crate::language::tr("Esportazione completata.").into();
                }
            }
            "reset" => {
                let reset = self.engine.reset_fields(&bytes, page)?;
                self.change(
                    ctx,
                    reset,
                    crate::language::tr("Campi della pagina ripristinati."),
                )?;
            }
            "attachment" => {
                if let Some(path) = rfd::FileDialog::new().pick_file() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let next = self.engine.attach(&bytes, page, &name, fs::read(&path)?)?;
                    self.change(ctx, next, crate::language::tr("File allegato alla pagina."))?;
                }
            }
            "number" => self.ask(
                c,
                crate::language::tr("Numero pagina · in basso"),
                "{pagina} / {totale}",
            ),
            "footer" => self.ask(c, crate::language::tr("Intestazione e piè di pagina"), ""),
            "watermark" => self.ask(
                c,
                crate::language::tr("Filigrana"),
                crate::language::tr("BOZZA"),
            ),
            "bates" => self.ask(c, crate::language::tr("Numeri Bates"), "DOC-{bates}"),
            _ if view_only => {
                return Err(
                    crate::language::tr("Pagina in sola lettura per questo strumento.").into(),
                )
            }
            "image" => {
                if let Some((img, info)) = image_source()? {
                    self.insert_image(ctx, &img, info)?;
                }
            }
            "text" => self.begin("text"),
            "signature" | "initial" | "name" | "date" => self.fill_tool(ctx, c)?,
            "note" | "free" | "url" | "check" | "field" | "combo" | "list" | "sigfield"
            | "radio" | "button" | "stamp" | "ink" | "line" | "oval" | "crop" | "highlight"
            | "strike" | "underline" | "white" => self.begin(c),
            _ => return Err(crate::language::tr("Comando non ancora disponibile.").into()),
        }
        Ok(())
    }
    fn signature_field(&self, index: usize) -> Result<&Field> {
        self.view
            .as_ref()
            .filter(|v| self.modify && !v.read_only && self.ui.angle == 0)
            .and_then(|v| v.fields.get(index))
            .filter(|f| f.movable_signature())
            .ok_or_else(|| {
                crate::language::tr(
                    "Scegli Modifica o Modulistica e seleziona un campo firma vuoto.",
                )
                .into()
            })
    }

    pub(super) fn select_signature_field(&mut self, index: usize) -> Result<()> {
        let ink = self.signature_field(index)?.ink_signature;
        self.ui.signature_widget = Some(index);
        self.ui.draw = "";
        self.ui.graphic = None;
        self.ui.mix.clear();
        self.ui.explicit_multi = false;
        self.selected = None;
        self.status = if ink {
            crate::language::tr("Firma grafica. Trascina o usa le frecce per spostarla. Le maniglie conservano le proporzioni.")
        } else {
            crate::language::tr("Campo firma vuoto. Trascina per spostare, usa le maniglie per ridimensionare o fai doppio clic per rinominare.")
        }.into();
        Ok(())
    }

    pub(super) fn change_signature_field(
        &mut self,
        ctx: &Context,
        edit: SignatureFieldEdit<'_>,
    ) -> Result<()> {
        let i = self
            .ui
            .signature_widget
            .ok_or(crate::language::tr("Seleziona un campo firma vuoto."))?;
        let field = self.signature_field(i)?;
        let id = field.id;
        let ink = field.ink_signature;
        let doc = self.current();
        let remove = matches!(edit, SignatureFieldEdit::Remove);
        let next = if ink {
            self.engine
                .edit_ink_signature(doc.history.current(), doc.page, id, edit)?
        } else {
            self.engine
                .edit_signature_field(doc.history.current(), doc.page, id, edit)?
        };
        self.change(
            ctx,
            next,
            if ink && remove {
                crate::language::tr("Firma grafica eliminata.")
            } else if ink {
                crate::language::tr("Firma grafica aggiornata.")
            } else if remove {
                crate::language::tr("Campo firma eliminato.")
            } else {
                crate::language::tr("Campo firma aggiornato.")
            },
        )?;
        if !remove {
            self.ui.signature_widget = self.view.as_ref().and_then(|v| {
                v.fields
                    .iter()
                    .position(|f| f.id == id && f.movable_signature())
            });
        }
        Ok(())
    }

    pub(super) fn edit_field(&mut self, ctx: &Context, index: usize) -> Result<()> {
        let d = self.current();
        let f = self
            .view
            .as_ref()
            .and_then(|v| v.fields.get(index))
            .ok_or(crate::language::tr("Campo assente."))?;
        if f.movable_signature() {
            return self.select_signature_field(index);
        }
        if !f.editable {
            return Err(crate::language::tr("Campo complesso o di sola lettura.").into());
        }
        if f.check || f.radio.is_some() {
            let v = if f.value.is_empty() || f.radio.is_some() {
                "Yes"
            } else {
                ""
            };
            let next = self.engine.fill(d.history.current(), d.page, f.id, v)?;
            self.change(ctx, next, crate::language::tr("Casella aggiornata."))?;
        } else {
            self.ui.dialog = Some(fill_sign::dialog_for(f));
        }
        Ok(())
    }
    pub(super) fn paint(&mut self, ctx: &Context, c: &'static str, r: [f32; 4]) -> Result<()> {
        if matches!(c, "quick-place" | "quick-text-place" | "quick-symbol") {
            return self.place_quick(ctx, c, r);
        }
        if self.special_paint(ctx, c, r)? {
            return Ok(());
        }
        let page = self.current().page;
        let bytes = self.current().history.current().clone();
        let [l, b, x, t] = r;
        let data = match c {
            #[cfg(target_os = "macos")]
            "ocrarea" => {
                let view = self
                    .view
                    .as_ref()
                    .ok_or(crate::language::tr("Pagina assente."))?;
                let screen = Canvas {
                    origin: view.origin,
                    rect: Rect::from_min_size(Pos2::ZERO, view.points),
                    scale: 1.,
                    rotation: view.rotation,
                }
                .screen(r);
                return self.recognize_area([
                    screen.left(),
                    view.points.y - screen.bottom(),
                    screen.right(),
                    view.points.y - screen.top(),
                ]);
            }
            "snapshot" => {
                self.engine.check_extraction(&bytes)?;
                let view = self
                    .view
                    .as_ref()
                    .ok_or(crate::language::tr("Pagina assente."))?;
                let img = self.engine.render_page(&bytes, page, 2000)?;
                let displayed = Canvas {
                    origin: view.origin,
                    rect: Rect::from_min_size(Pos2::ZERO, view.points),
                    scale: 1.,
                    rotation: view.rotation,
                }
                .screen(r);
                let (l, b, x, t) = (
                    displayed.left(),
                    view.points.y - displayed.bottom(),
                    displayed.right(),
                    view.points.y - displayed.top(),
                );
                let (sx, sy) = (
                    img.width() as f32 / view.points.x,
                    img.height() as f32 / view.points.y,
                );
                let left = (l * sx).max(0.) as u32;
                let right = ((x * sx) as u32).min(img.width());
                let top = ((view.points.y - t) * sy).max(0.) as u32;
                let bottom = (((view.points.y - b) * sy) as u32).min(img.height());
                if left >= right || top >= bottom {
                    return Err(crate::language::tr("Ritaglio vuoto.").into());
                }
                let region =
                    ::image::imageops::crop_imm(&img, left, top, right - left, bottom - top)
                        .to_image();
                ctx.copy_image(ColorImage::from_rgba_unmultiplied(
                    [region.width() as usize, region.height() as usize],
                    region.as_raw(),
                ));
                self.status =
                    crate::language::tr("Istantanea copiata negli appunti di sistema.").into();
                self.ui.draw = "";
                return Ok(());
            }
            "select" => {
                if let Some(selected) = self
                    .ui
                    .selected_text
                    .as_mut()
                    .filter(|s| s.matches(&bytes, page))
                {
                    selected.drag([l, t], [x, b]);
                }
                return Ok(());
            }
            "cropimage" => self.engine.crop_image(
                &bytes,
                self.selected
                    .as_ref()
                    .ok_or(crate::language::tr("Seleziona un’immagine."))?,
                r,
            )?,
            "crop" => self.engine.page_op(&bytes, page, Op::Crop(r))?,
            "image" => {
                let img = self
                    .ui
                    .img
                    .take()
                    .ok_or(crate::language::tr("Immagine assente."))?;
                let info = self
                    .ui
                    .img_info
                    .take()
                    .unwrap_or_else(|| studio_pdf::image_layout::ImageInfo::from_image(&img));
                // Anche il vecchio strumento di posizionamento mantiene la misura
                // nativa: il rettangolo trascinato determina soltanto la posizione.
                let bounds = self
                    .view
                    .as_ref()
                    .ok_or(crate::language::tr("Pagina assente."))?
                    .image_placement(info, Some([r[0], r[3]]))
                    .ok_or(crate::language::tr("Dimensioni immagine non valide."))?;
                let next = self.engine.add_image(&bytes, page, bounds, &img)?;
                self.change(
                    ctx,
                    next,
                    crate::language::tr("Immagine inserita senza deformazioni."),
                )?;
                let index = self
                    .engine
                    .object_count(self.current().history.current(), page)?
                    - 1;
                self.selected = Some(self.engine.select_item(
                    self.current().history.current(),
                    page,
                    index,
                )?);
                self.ui.image_edit = Some(image_edit::ImageEdit::new(
                    index,
                    bounds,
                    info.pixels,
                    info.dpi,
                ));
                return Ok(());
            }
            "highlight" => self
                .engine
                .highlight(&bytes, page, r, self.ui.highlight_rgb)?,
            "white" => self.engine.cover(&bytes, page, r)?,
            "note" | "free" | "url" | "check" | "field" | "combo" | "list" | "sigfield"
            | "radio" | "button" | "stamp" => {
                let (title, initial) = match c {
                    "url" => (crate::language::tr("Collegamento web"), "https://"),
                    "combo" => (
                        crate::language::tr("Nome della casella combinata"),
                        crate::language::tr("Scelta"),
                    ),
                    "list" => (
                        crate::language::tr("Nome della lista"),
                        crate::language::tr("Elenco"),
                    ),
                    "radio" => (
                        crate::language::tr("Nome del gruppo di pulsanti"),
                        crate::language::tr("Gruppo"),
                    ),
                    "button" => (
                        crate::language::tr("Nome e titolo del pulsante"),
                        crate::language::tr("Sito web"),
                    ),
                    "sigfield" => (
                        crate::language::tr("Nome del campo firma vuoto"),
                        crate::language::tr("Firma"),
                    ),
                    "check" => (
                        crate::language::tr("Nome della casella"),
                        crate::language::tr("Conferma"),
                    ),
                    "field" => (
                        crate::language::tr("Nome del campo"),
                        crate::language::tr("Campo"),
                    ),
                    "stamp" => (crate::language::tr("Timbro"), crate::language::tr("BOZZA")),
                    "free" => (crate::language::tr("Commento di testo"), ""),
                    _ => (crate::language::tr("Nota adesiva"), ""),
                };
                let mut dialog = Dialog::new(c, title, initial);
                if matches!(
                    c,
                    "check" | "field" | "combo" | "list" | "radio" | "button" | "sigfield"
                ) {
                    dialog.text = self.engine.unused_field_name(&bytes, initial)?;
                }
                dialog.rect = r;
                if matches!(c, "combo" | "list" | "radio") {
                    dialog.text2 = crate::language::tr("Opzione 1 | Opzione 2").into();
                }
                if c == "button" {
                    dialog.text2 = "https://".into();
                }
                self.ui.dialog = Some(dialog);
                return Ok(());
            }
            _ => {
                let kind = match c {
                    "line" => Mark::Line,
                    "oval" => Mark::Circle,
                    "ink" | "signature" => Mark::Ink,
                    "strike" => Mark::Strike,
                    "underline" => Mark::Underline,
                    _ => return Err(crate::language::tr("Strumento non disponibile.").into()),
                };
                self.engine
                    .annotate(&bytes, page, kind, r, "", &self.ui.points)?
            }
        };
        self.ui.img = None;
        self.change(ctx, data, crate::language::tr("Modifica applicata."))
    }
    pub(super) fn attachment_file(
        &mut self,
        ctx: &Context,
        index: usize,
        replace: bool,
    ) -> Result<()> {
        use std::io::Read;
        use studio_pdf::pages::ATTACHMENT_LIMIT;
        let bytes = self.current().history.current().clone();
        let files = self.engine.attachments(&bytes)?;
        let item = files
            .get(index)
            .ok_or(crate::language::tr("Allegato assente."))?;
        if replace {
            if !self.engine.allows_replacement(&bytes)? {
                return Err(crate::language::tr("Documento in sola lettura.").into());
            }
            let Some(path) = rfd::FileDialog::new()
                .set_title(crate::language::tr(
                    "Sostituisci il contenuto dell’allegato",
                ))
                .pick_file()
            else {
                return Ok(());
            };
            if !fs::symlink_metadata(&path)?.is_file() {
                return Err(crate::language::tr("Scegli un file locale regolare.").into());
            }
            let mut data = Vec::new();
            fs::File::open(path)?
                .take(ATTACHMENT_LIMIT as u64 + 1)
                .read_to_end(&mut data)?;
            let next = self.engine.replace_attachment(&bytes, index, data)?;
            self.change(
                ctx,
                next,
                crate::language::tr("Allegato sostituito. Il nome nel PDF è rimasto invariato."),
            )?;
        } else {
            let suggested = attachment_name(&item.name);
            let Some(path) = rfd::FileDialog::new()
                .set_title(crate::language::tr("Estrai allegato senza aprirlo"))
                .set_file_name(suggested)
                .save_file()
            else {
                return Ok(());
            };
            let data = self.engine.attachment_data(&bytes, index)?;
            store_attachment(&path, &data)?;
            self.status =
                crate::language::tr("Allegato estratto. Il file non è stato aperto.").into();
        }
        Ok(())
    }

    pub(super) fn submit(&mut self, ctx: &Context) -> Result<()> {
        if let Some(dialog) = self
            .ui
            .dialog
            .as_ref()
            .filter(|d| d.cmd == "rename-sigfield")
        {
            let index = self
                .ui
                .signature_widget
                .ok_or(crate::language::tr("Seleziona il campo da rinominare."))?;
            if dialog.field.as_ref().map(|f| f.id) != Some(self.signature_field(index)?.id) {
                return Err(
                    crate::language::tr("Il campo è cambiato. Selezionalo di nuovo.").into(),
                );
            }
            let name = dialog.text.clone();
            self.change_signature_field(ctx, SignatureFieldEdit::Rename(&name))?;
            self.ui.dialog = None;
            return Ok(());
        }
        if self.ui.dialog.as_ref().is_some_and(|d| d.cmd == "fill") {
            return self.submit_form(ctx);
        }
        if let Some(dialog) = self.ui.dialog.as_mut().filter(|d| d.cmd == "batch") {
            return batch::submit(dialog);
        }
        if self
            .ui
            .dialog
            .as_ref()
            .is_some_and(|d| matches!(d.cmd, "review_compare" | "review_comments"))
        {
            return Ok(());
        }
        if self
            .ui
            .dialog
            .as_ref()
            .is_some_and(|d| d.cmd == "smart-fill")
        {
            return self.submit_smart(ctx);
        }
        if self.special_submit(ctx)? {
            return Ok(());
        }
        let ask = self
            .ui
            .dialog
            .as_ref()
            .ok_or(crate::language::tr("Finestra assente."))?;
        let (a, b) = (ask.text.trim(), ask.text2.trim());
        let page = self.current().page;
        let bytes = self.current().history.current().clone();
        let n = self.engine.page_count(&bytes)?;
        let index = |s: &str| -> Result<i32> {
            let v = s.parse::<i32>()?;
            if (1..=n).contains(&v) {
                Ok(v - 1)
            } else {
                Err(crate::language::tr("Pagina fuori intervallo.").into())
            }
        };
        let result = match ask.cmd {
            #[cfg(target_os = "macos")]
            "ocrsettings" => {
                self.ui.ocr_prefs = ask.extra.recognition.prefs;
                self.ui.dialog = None;
                return Ok(());
            }
            #[cfg(target_os = "macos")]
            "ocr" | "ocrimage" | "ocrselected" => {
                let source = match ask.cmd {
                    "ocrimage" => {
                        let Some((img, info)) = image_source()? else {
                            return Ok(());
                        };
                        self.engine.image_document(&img, info.natural_points())?
                    }
                    "ocrselected" => {
                        self.engine.check_extraction(&bytes)?;
                        let sel = self
                            .selected
                            .as_ref()
                            .ok_or(crate::language::tr("Seleziona un’immagine."))?;
                        let img = self.engine.selected_image(sel)?;
                        let info = studio_pdf::image_layout::ImageInfo::from_image(&img);
                        self.engine.image_document(&img, info.natural_points())?
                    }
                    _ => bytes,
                };
                return self.begin_ocr(source, ask.extra.recognition, ask.cmd == "ocr", None);
            }
            #[cfg(target_os = "macos")]
            "ocrprogress" => {
                let job = ask
                    .extra
                    .ocr
                    .as_ref()
                    .ok_or(crate::language::tr("Riconoscimento interrotto."))?;
                let data = job
                    .output
                    .as_ref()
                    .ok_or(crate::language::tr("Riconoscimento in corso."))?;
                let (title, ext) = job.format.file();
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(title)
                    .set_file_name(&ask.text)
                    .add_filter(title, &[ext])
                    .save_file()
                {
                    store(&path, data)?;
                    self.ui.dialog = None;
                    self.status = crate::language::tr("Copia OCR salvata.").into();
                }
                return Ok(());
            }
            "pptxformat" => {
                let mode = if ask.extra.choice == 0 {
                    studio_pdf::Office::Slides
                } else {
                    studio_pdf::Office::SlideImages
                };
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(crate::language::tr("Salva presentazione PowerPoint"))
                    .set_file_name(format!("{}.pptx", self.current().name))
                    .add_filter("PowerPoint", &["pptx"])
                    .save_file()
                {
                    saving::write_copy(&path, &self.engine.office(&bytes, mode)?)?;
                    self.ui.dialog = None;
                    self.status = crate::language::tr("Presentazione PowerPoint salvata.").into();
                }
                return Ok(());
            }
            "wordformat" => {
                let format = if ask.extra.choice != 0 {
                    studio_pdf::Office::WordPages
                } else if ask.extra.flags[0] {
                    studio_pdf::Office::WordTables
                } else {
                    studio_pdf::Office::Word
                };
                if let Some(path) = rfd::FileDialog::new()
                    .set_title(crate::language::tr("Salva documento Word"))
                    .set_file_name(format!("{}.docx", self.current().name))
                    .add_filter("Word", &["docx"])
                    .save_file()
                {
                    saving::write_copy(&path, &self.engine.office(&bytes, format)?)?;
                    self.ui.dialog = None;
                    self.status = crate::language::tr("Documento Word salvato.").into();
                }
                return Ok(());
            }
            "metadata" => self.engine.page_op(&bytes, page, Op::Metadata)?,
            "unmark" => self
                .engine
                .remove_marks(&bytes, if a == "all" { None } else { Some(a.parse()?) })?,
            "deletepage" => self.engine.page_op(&bytes, page, Op::Delete)?,
            "size" => self
                .engine
                .page_op(&bytes, page, Op::Size(a.parse()?, b.parse()?))?,
            "background" => self
                .engine
                .page_op(&bytes, page, Op::Background(ask.color))?,
            "margin" => {
                let m = a.parse::<f32>()?;
                let v = self
                    .view
                    .as_ref()
                    .ok_or(crate::language::tr("Pagina assente."))?;
                let p = v.logical_max();
                self.engine.page_op(
                    &bytes,
                    page,
                    Op::Crop([v.origin.x + m, v.origin.y + m, p.x - m, p.y - m]),
                )?
            }
            "move" => {
                self.op(ctx, Op::Move(index(a)?))?;
                self.ui.dialog = None;
                return Ok(());
            }
            "bookmark-add" => self.engine.add_bookmark(&bytes, page, a)?,
            "bookmark-rename" => {
                if b != format!("{}:{}", self.current().id, self.current().revision) {
                    return Err(crate::language::tr(
                        "Documento cambiato. Seleziona di nuovo il segnalibro.",
                    )
                    .into());
                }
                self.engine.rename_bookmark(&bytes, ask.extra.choice, a)?
            }
            "extract" => {
                let part = if ask.extra.choice == 0 {
                    self.engine.extract_range(&bytes, index(a)?, index(b)?)?
                } else {
                    self.engine.extract_pages(&bytes, a)?
                };
                self.open_generated(ctx, crate::language::tr("Pagine estratte"), part)?;
                self.ui.dialog = None;
                return Ok(());
            }
            "split" => {
                use studio_pdf::pages::Split;
                let how = match ask.extra.choice {
                    0 => Split::After(a),
                    1 => Split::Every(a.parse().map_err(|_| {
                        crate::language::tr("Indica il numero di pagine per parte.")
                    })?),
                    _ => Split::Bookmarks,
                };
                let mut parts = self.engine.split_pages(&bytes, how)?;
                if self.docs.len() + parts.len() > 128 {
                    return Err(crate::language::tr(
                        "Chiudi alcune schede prima di aprire tutte le parti.",
                    )
                    .into());
                }
                // Validate the active view before publishing any tabs. The other
                // parts are already verified PDF snapshots, loaded on demand.
                let count = parts.len();
                let last = parts
                    .pop()
                    .ok_or(crate::language::tr("Nessuna parte da aprire."))?;
                let docs = parts.into_iter().enumerate().map(|(i, data)| {
                    let mut doc = Document::new(
                        &if crate::language::english() {
                            format!("Part {}", i + 1)
                        } else {
                            format!("Parte {}", i + 1)
                        },
                        data,
                    );
                    doc.needs_save = true;
                    doc
                });
                self.open_generated(
                    ctx,
                    &if crate::language::english() {
                        format!("Part {count}")
                    } else {
                        format!("Parte {count}")
                    },
                    last,
                )?;
                self.docs.splice(self.active..self.active, docs);
                self.active = self.docs.len() - 1;
                self.ui.dialog = None;
                self.status = if crate::language::english() {
                    format!("Opened {count} parts in separate tabs.")
                } else {
                    format!("Aperte {count} parti in schede separate.")
                };
                return Ok(());
            }
            "number" | "bates" => self.engine.decorate(&bytes, a, 0)?,
            "footer" => {
                let mut d = bytes.clone();
                if !a.is_empty() {
                    d = self.engine.decorate(&d, a, 1)?;
                }
                if !b.is_empty() {
                    d = self.engine.decorate(&d, b, 0)?;
                }
                if a.is_empty() && b.is_empty() {
                    return Err(crate::language::tr("Inserisci un testo.").into());
                }
                d
            }
            "watermark" => self.engine.decorate(&bytes, a, 2)?,
            "note" | "free" | "url" | "check" | "field" | "combo" | "list" | "sigfield"
            | "radio" | "button" | "stamp" => {
                let mark = match ask.cmd {
                    "note" => Mark::Note,
                    "url" => Mark::Link,
                    "combo" => Mark::Combo,
                    "list" => Mark::List,
                    "sigfield" => Mark::SignatureField,
                    "radio" => Mark::Radio,
                    "button" => Mark::Button,
                    "check" => Mark::Check,
                    "field" if ask.extra.flags[0] => Mark::MultilineField,
                    "field" => Mark::TextField,
                    "free" => Mark::FreeText,
                    _ => Mark::Stamp,
                };
                let content = if b.is_empty() {
                    a.to_owned()
                } else {
                    format!("{a}\n{b}")
                };
                self.engine
                    .annotate(&bytes, page, mark, ask.rect, &content, &[])?
            }
            _ => {
                self.ui.dialog = None;
                return Ok(());
            }
        };
        let created_signature = ask.cmd == "sigfield";
        self.change(ctx, result, crate::language::tr("Modifica applicata."))?;
        self.ui.dialog = None;
        if created_signature {
            if let Some(i) = self
                .view
                .as_ref()
                .and_then(|v| v.fields.iter().rposition(|f| f.empty_signature))
            {
                if self.signature_field(i).is_ok() {
                    self.select_signature_field(i)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod page_commands {
    use super::*;
    #[test]
    fn sidebar_and_bookmark_actions_keep_the_original_and_undo() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let source = studio.engine.blank()?;
        studio.open_doc(&ctx, "Segnalibri", source.clone())?;
        studio.action(&ctx, Action::Cmd("bookmarks"))?;
        studio.action(&ctx, Action::Cmd("bookmark-add"))?;
        studio.ui.dialog.as_mut().unwrap().text = "Primo capitolo".into();
        studio.action(&ctx, Action::Submit)?;
        assert!(studio.current().dirty());
        let _ = ctx.run(RawInput::default(), |ctx| studio.panels(ctx, &mut None));
        let links = studio.ui.bookmarks.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(links[0].title, "Primo capitolo");
        assert_eq!(links[0].page, Some(0));
        studio.action(&ctx, Action::RenameBookmark(0))?;
        studio.ui.dialog.as_mut().unwrap().text = "Nuovo titolo".into();
        studio.action(&ctx, Action::Submit)?;
        assert_eq!(
            studio
                .engine
                .bookmarks(studio.current().history.current())?[0]
                .title,
            "Nuovo titolo"
        );
        studio.action(&ctx, Action::Undo)?;
        assert_eq!(
            studio
                .engine
                .bookmarks(studio.current().history.current())?[0]
                .title,
            "Primo capitolo"
        );
        studio.action(&ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(studio.current().history.current(), &source));
        assert!(studio.ui.bookmarks.is_none());
        studio.action(&ctx, Action::Cmd("sidebar"))?;
        assert!(studio.ui.sidebar && !studio.ui.bookmarks_open);
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn policy_safe_pdfkit_and_sanitize_roundtrip() -> Result<()> {
        use lopdf::{dictionary, Document, Object};
        let engine = Engine::load(&library()?)?;
        let source = engine.blank()?;
        let rect = [30., 30., 130., 60.];
        assert!(engine
            .annotate(
                &source,
                0,
                studio_pdf::Mark::Link,
                rect,
                "file:///invalid",
                &[]
            )
            .is_err());
        let source = engine.annotate(
            &source,
            0,
            studio_pdf::Mark::Link,
            rect,
            "mailto:test@example.invalid",
            &[],
        )?;
        let source = engine.attach(&source, 0, "note.txt", b"data".to_vec())?;
        let mut d = Document::load_mem(&source)?;
        let first=d.add_object(dictionary!{"S"=>"Launch","Next"=>vec![Object::Dictionary(dictionary!{"S"=>"SubmitForm"}),Object::Dictionary(dictionary!{"S"=>"JavaScript"})]});
        d.catalog_mut()?.set("OpenAction", first);
        d.catalog_mut()?.set("Nested", dictionary! {"S"=>"GoToR"});
        let mut before = Vec::new();
        d.save_to(&mut before)?;
        let passive = studio_pdf::security::passive_pdfkit_copy(&before)?;
        let (clean, report) = engine.sanitize(&before, false)?;
        assert!(report.actions > 0);
        for bytes in [&passive[..], &clean[..]] {
            let d = Document::load_mem(bytes)?;
            assert!(!d.catalog()?.has(b"OpenAction"));
            assert!(!d.catalog()?.get(b"Nested")?.as_dict()?.has(b"S"));
            assert!(engine.attachments(bytes)?.is_empty());
            assert_eq!(d.get_pages().len(), 1);
        }
        assert_eq!(engine.attachments(&before)?.len(), 1);
        Ok(())
    }

    #[test]
    fn sidebar_attachment_does_not_open_files_or_overwrite_destinations() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let source = studio.engine.blank()?;
        let source = studio
            .engine
            .attach(&source, 0, "nota.txt", b"Prima".to_vec())?;
        studio.open_doc(&ctx, "Allegati", source.clone())?;
        studio.action(&ctx, Action::Cmd("bookmarks"))?;
        let _ = ctx.run(RawInput::default(), |ctx| studio.panels(ctx, &mut None));
        let files = studio.ui.attachments.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(files[0].name, "nota.txt");
        let revised = studio
            .engine
            .replace_attachment(&source, 0, b"Dopo".to_vec())?;
        studio.change(&ctx, revised.clone(), "")?;
        assert_eq!(studio.engine.attachment_data(&revised, 0)?, b"Dopo");
        studio.action(&ctx, Action::Undo)?;
        assert!(Arc::ptr_eq(studio.current().history.current(), &source));
        let target =
            std::env::temp_dir().join(format!("studio-attachment-{}.txt", std::process::id()));
        assert!(
            crate::saving::write_prepared(&target, b"unpublished", None, |_| Err(
                "quarantena fallita".into()
            ))
            .is_err()
        );
        assert!(!target.exists());
        store_attachment(&target, b"Prima")?;
        assert!(store_attachment(&target, b"Dopo").is_err());
        #[cfg(target_os = "macos")]
        {
            use std::os::fd::AsRawFd;
            let file = fs::File::open(&target)?;
            assert!(
                unsafe {
                    libc::fgetxattr(
                        file.as_raw_fd(),
                        c"com.apple.quarantine".as_ptr(),
                        std::ptr::null_mut(),
                        0,
                        0,
                        0,
                    )
                } > 0
            );
        }
        assert_eq!(fs::read(&target)?, b"Prima");
        fs::remove_file(target)?;
        Ok(())
    }

    #[test]
    fn policy_attachment_names() {
        assert_eq!(
            attachment_name("../../cartella/file.pdf.app"),
            "file_pdf.bin"
        );
        assert_eq!(attachment_name(r"..\..\prova.TxT"), "prova.txt");
        assert_eq!(attachment_name("dati\u{202e}.exe"), "dati_.bin");
        assert!(attachment_name(&"愛".repeat(300)).len() < 160);
        assert!(store_attachment(Path::new("x.command"), b"").is_err());
    }
    #[test]
    fn object_commands_group_sort_select_and_ungroup() -> Result<()> {
        let ctx = Context::default();
        let mut studio = Studio::new(Engine::load(&library()?)?, false, None);
        let mut data = studio.engine.blank()?;
        for i in 1..=3 {
            data = studio.engine.insert_text(
                &data,
                0,
                [30., 100. * i as f32],
                &format!("Riga {i}"),
                TextStylePdf::default(),
            )?;
        }
        studio.open_doc(&ctx, "Gruppi", data)?;
        studio.action(&ctx, Action::Box([20., 70., 200., 230.]))?;
        studio.action(&ctx, Action::Cmd("group-objects"))?;
        studio.action(&ctx, Action::Clear)?;
        studio.action(&ctx, Action::Pick(1, true))?;
        assert!(studio.selected.as_ref().unwrap().is_group());
        assert!(studio.edit.is_none());
        studio.action(
            &ctx,
            Action::Transform([20., 70., 200., 230.], [40., 70., 220., 230.]),
        )?;
        assert!(studio.selected.as_ref().unwrap().is_group());
        studio.action(&ctx, Action::Cmd("order-front"))?;
        assert_eq!(studio.selected.as_ref().unwrap().indices(), &[1, 2]);
        studio.action(&ctx, Action::Cmd("ungroup-objects"))?;
        studio.action(&ctx, Action::Pick(2, false))?;
        assert_eq!(studio.selected.as_ref().unwrap().count(), 1);
        Ok(())
    }
}
