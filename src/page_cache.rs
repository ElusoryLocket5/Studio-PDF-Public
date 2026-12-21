//! Viste recenti della sola scheda e revisione attive. Il lettore isolato
//! può mantenere il PDF aperto per una breve serie di richieste.
use super::{Context, Document, Engine, Result, View};
use std::collections::VecDeque;
use std::sync::{Arc, Weak};

const MAX_PAGES: usize = 8;
const MAX_METADATA: usize = 64 * 1024 * 1024;

impl View {
    // Measured once, never on a scroll frame. A dense page can stay while
    // many small ones still fit. Include nested clip paths and glyph stops.
    fn texture_bytes(&self) -> usize {
        self.texture.byte_size() + self.drag_layers.as_ref().map_or(0, |layers| layers.bytes())
    }

    pub(super) fn page_storage(&self) -> usize {
        fn bytes<T>(v: &Vec<T>) -> usize {
            v.capacity() * size_of::<T>()
        }
        use studio_pdf::{Element, Kind};
        bytes(&self.items)
            + bytes(&self.fragments)
            + bytes(&self.graphics)
            + bytes(&self.group_targets)
            + bytes(&self.groups)
            + self.prepared.storage()
            + (self.photo_frames.len() + self.rotated_text.len()) * 128
            + self
                .items
                .iter()
                .map(|i| {
                    i.font.as_ref().map_or(0, |(s, _)| s.capacity())
                        + if let Kind::Text(s) = &i.kind {
                            s.capacity()
                        } else {
                            0
                        }
                })
                .sum::<usize>()
            + self
                .fragments
                .iter()
                .map(|f| f.text.capacity() + bytes(&f.indices))
                .sum::<usize>()
            + self
                .graphics
                .iter()
                .chain(&self.group_targets)
                .map(|g| g.path_storage())
                .sum::<usize>()
            + self
                .groups
                .iter()
                .map(|g| {
                    bytes(g)
                        + g.iter()
                            .map(|e| match e {
                                Element::Item(_) => 0,
                                Element::Graphic { indices, children } => {
                                    bytes(indices) + bytes(children)
                                }
                            })
                            .sum::<usize>()
                })
                .sum::<usize>()
    }
}
const MAX_TEXTURES: usize = 96 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Cache {
    source: Option<(u64, Weak<[u8]>)>,
    pages: VecDeque<(i32, View)>,
    pub(super) ahead: super::continuous::Ahead,
    pub(super) reader: studio_pdf::worker::PageReader,
    // Passaggio, nello stesso fotogramma, di una pagina già preparata
    // dal lettore continuo. Non entra nella cronologia delle anteprime.
    prepared: Option<(i32, View)>,
    #[cfg(test)]
    hits: usize,
}

impl Cache {
    fn same(&self, doc: &Document) -> bool {
        self.source.as_ref().is_some_and(|(id, bytes)| {
            *id == doc.id && bytes.ptr_eq(&Arc::downgrade(doc.history.current()))
        })
    }

    pub(super) fn recent(&self, doc: &Document) -> Option<[i32; MAX_PAGES]> {
        self.same(doc)
            .then(|| std::array::from_fn(|i| self.pages.get(i).map_or(-1, |p| p.0)))
    }

    pub(super) fn ready(&self, doc: &Document, page: i32) -> bool {
        self.view(doc, page).is_some()
    }

    pub(super) fn view(&self, doc: &Document, page: i32) -> Option<&View> {
        if !self.same(doc) {
            return None;
        }
        self.pages.iter().find(|(i, _)| *i == page).map(|(_, v)| v)
    }

    pub(super) fn prepare(&mut self, doc: &Document, page: i32, view: View) -> bool {
        if !self.same(doc) || !(0..view.pages).contains(&page) {
            return false;
        }
        self.prepared = Some((page, view));
        true
    }

    pub(super) fn bind(&mut self, doc: Option<&Document>) {
        self.prepared = None;
        if doc.is_some_and(|d| self.same(d)) {
            return;
        }
        self.pages.clear();
        self.ahead = Default::default();
        self.reader = Default::default();
        self.source = doc.map(|d| (d.id, Arc::downgrade(d.history.current())));
    }

    // Retain only display textures for a page-local edit. Prepared selections,
    // fields, object indices and workers remain tied to the exact snapshot.
    pub(super) fn surfaces(&self, before: &super::Snapshot) -> Vec<(usize, super::TextureHandle)> {
        if self
            .source
            .as_ref()
            .is_none_or(|(_, source)| !source.ptr_eq(&Arc::downgrade(before)))
        {
            return Vec::new();
        }
        self.pages
            .iter()
            .filter(|(index, view)| {
                *index >= 0 && !view.encrypted && !view.read_only && view.fields.is_empty()
            })
            .map(|(index, view)| (*index as usize, view.texture.clone()))
            .collect()
    }

    pub(super) fn prefetch_budget(&self) -> usize {
        // Make room for one more peer only when recent pages are light.
        let bytes: usize = self.pages.iter().map(|(_, v)| v.texture_bytes()).sum();
        let meta: usize = self.pages.iter().map(|(_, v)| v.meta_bytes).sum();
        if self.pages.len() < MAX_PAGES - 1 && bytes < MAX_TEXTURES / 2 && meta < MAX_METADATA / 2 {
            3
        } else {
            2
        }
    }

    pub(super) fn remember(&mut self, page: i32, mut view: View) {
        view.solo_photo = Default::default();
        // Release optional compositing layers before evicting complete pages.
        let mut bytes = view.texture_bytes();
        if bytes > MAX_TEXTURES {
            view.drag_layers = None;
            bytes = view.texture_bytes();
        }
        if view.read_only
            || view.encrypted
            || bytes == 0
            || bytes > MAX_TEXTURES
            || !view.fields.is_empty()
            || view.meta_bytes > MAX_METADATA
        {
            return;
        }
        self.pages.retain(|(index, _)| *index != page);
        let mut pressure = bytes
            + self
                .pages
                .iter()
                .map(|(_, v)| v.texture_bytes())
                .sum::<usize>();
        for (_, v) in &mut self.pages {
            if pressure <= MAX_TEXTURES {
                break;
            }
            if let Some(layers) = v.drag_layers.take() {
                pressure = pressure.saturating_sub(layers.bytes());
            }
        }
        while self.pages.len() >= MAX_PAGES
            || view.meta_bytes + self.pages.iter().map(|(_, v)| v.meta_bytes).sum::<usize>()
                > MAX_METADATA
            || bytes
                + self
                    .pages
                    .iter()
                    .map(|(_, v)| v.texture_bytes())
                    .sum::<usize>()
                > MAX_TEXTURES
        {
            self.pages.pop_front();
        }
        self.pages.push_back((page, view));
    }

    pub(super) fn navigate(
        &mut self,
        ctx: &Context,
        engine: &Engine,
        doc: &Document,
        requested: i32,
        current: &mut Option<View>,
    ) -> Result<i32> {
        let same = self.same(doc) && current.is_some();
        if same {
            self.collect_ahead(doc.page);
        }
        let page = if let Some(view) = current.as_ref().filter(|_| same) {
            let target = requested.min(view.pages - 1).max(0);
            if doc.page == target {
                return Ok(target);
            }
            target
        } else {
            requested
        };
        let cached = self
            .prepared
            .take()
            .filter(|(i, _)| same && *i == page)
            .or_else(|| {
                self.pages
                    .iter()
                    .position(|(i, _)| same && *i == page)
                    .and_then(|i| self.pages.remove(i))
            });
        // Il cambio di vista avviene solo dopo una lettura riuscita. In caso
        // di errore rimangono validi sia il documento sia la selezione.
        let (page, view) = if let Some(saved) = cached {
            #[cfg(test)]
            {
                self.hits += 1;
            }
            saved
        } else {
            let bytes = doc.history.current();
            let prior = self
                .source
                .as_ref()
                .filter(|(id, _)| *id == doc.id && !same && bytes.len() >= 16 << 20)
                .and_then(|(_, source)| source.upgrade());
            let (preview, page) = if same {
                (self.reader.preview(engine, bytes, page)?, page)
            } else if let Some(previous) = prior {
                // Undo/Redo within one tab. Keep the warm reader, but drop
                // all indices and textures before adopting the new snapshot.
                let (reader, preview, page) =
                    self.reader.after_edit(engine, &previous, bytes, page)?;
                self.bind(Some(doc));
                self.reader = reader;
                (preview, page)
            } else {
                self.reader.navigation(engine, bytes, page)?
            };
            (page, View::from_preview(ctx, engine, bytes, page, preview))
        };
        if let Some(old) = current.replace(view).filter(|_| same) {
            self.remember(doc.page, old);
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{library, Action, Snapshot, Studio, TextStylePdf};
    use std::time::Instant;

    fn setup() -> Result<(Studio, Context)> {
        let engine = Engine::load(&library()?)?;
        let source: Snapshot = Arc::from(&include_bytes!("../output/pdf/A-origine.pdf")[..]);
        let source = engine.import_pages(&source, &source, engine.page_count(&source)?, false)?;
        let source = engine.import_pages(&source, &source, engine.page_count(&source)?, false)?;
        let ctx = Context::default();
        let mut studio = Studio::new(engine, true, None);
        studio.open_doc(&ctx, "Pagine sintetiche", source)?;
        Ok((studio, ctx))
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn ritorno_alla_pagina_riutilizza_la_vista_e_rispetta_il_limite() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        let first = studio.view.as_ref().unwrap().texture.id();
        let start = Instant::now();
        for p in [1, 2] {
            studio.action(&ctx, Action::Page(p))?;
        }
        let cold = start.elapsed();
        assert_eq!(studio.ui.page_cache.pages.len(), 2);
        let start = Instant::now();
        for p in [0, 1, 2, 0, 1, 2, 0] {
            studio.action(&ctx, Action::Page(p))?;
        }
        let warm = start.elapsed();
        let cache = &studio.ui.page_cache;
        assert_eq!(cache.hits, 7);
        let bytes = cache
            .pages
            .iter()
            .map(|(_, v)| v.texture_bytes())
            .sum::<usize>();
        assert!(bytes <= MAX_TEXTURES);
        assert_eq!(studio.view.as_ref().unwrap().texture.id(), first);
        eprintln!(
            "Due nuove pagine {cold:?}, sette ritorni {warm:?}. Texture aggiuntive {bytes} byte."
        );
        for p in [1, 2, 3] {
            studio.action(&ctx, Action::Page(p))?;
        }
        assert_eq!(studio.ui.page_cache.pages.len(), 3);
        assert!(studio.ui.page_cache.ready(studio.current(), 0));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn spread_reuses_the_passive_page_and_eviction_is_bounded() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        studio.action(&ctx, Action::Cmd("spread"))?;
        studio.partner(&ctx);
        let right = studio.ui.partner.as_ref().unwrap().0.id();
        assert!(studio.ui.page_cache.ready(studio.current(), 1));
        studio.action(&ctx, Action::Page(1))?;
        assert_eq!(studio.view.as_ref().unwrap().texture.id(), right);
        assert_eq!(studio.ui.page_cache.hits, 1);

        let mut data = studio.current().history.current().clone();
        while studio.engine.page_count(&data)? < MAX_PAGES as i32 + 3 {
            data = studio.engine.import_pages(
                &data,
                &data,
                studio.engine.page_count(&data)?,
                false,
            )?;
        }
        studio.open_doc(&ctx, "Scorrimento", data)?;
        for page in 1..MAX_PAGES as i32 + 3 {
            studio.action(&ctx, Action::Page(page))?;
            let saved = &studio.ui.page_cache.pages;
            assert!(saved.len() <= MAX_PAGES);
            assert!(saved.iter().map(|(_, v)| v.texture_bytes()).sum::<usize>() <= MAX_TEXTURES);
        }
        assert!(!studio.ui.page_cache.ready(studio.current(), 0));
        let page = studio.current().page - 1;
        assert!(studio.ui.page_cache.ready(studio.current(), page));
        Ok(())
    }

    #[test]
    #[ignore = "richiede PDFIUM_LIB"]
    fn modifica_annulla_cambio_scheda_e_documento_non_valido() -> Result<()> {
        let (mut studio, ctx) = setup()?;
        studio.action(&ctx, Action::Page(1))?;
        let source = studio.current().history.current().clone();
        let updated =
            studio
                .engine
                .insert_text(&source, 1, [40., 20.], "Prova", TextStylePdf::default())?;
        studio.change(&ctx, updated, "Bozza.")?;
        assert!(studio.ui.page_cache.pages.is_empty());
        studio.action(&ctx, Action::Page(0))?;
        studio.action(&ctx, Action::Undo)?;
        assert!(studio.ui.page_cache.pages.is_empty());
        studio.action(&ctx, Action::Page(1))?;
        let active = studio.active;
        let id = studio.view.as_ref().unwrap().texture.id();
        studio
            .docs
            .push(Document::new("Incompleto", Arc::from(&b"%PDF-1.6"[..])));
        assert!(studio.action(&ctx, Action::Switch(active + 1)).is_err());
        assert_eq!(studio.active, active);
        assert_eq!(studio.view.as_ref().unwrap().texture.id(), id);
        assert_eq!(studio.ui.page_cache.pages.len(), 1);
        studio.open_doc(&ctx, "Altra scheda", source)?;
        assert!(studio.ui.page_cache.pages.is_empty());
        let mut view = studio.view.take().unwrap();
        view.read_only = true;
        studio.ui.page_cache.remember(0, view);
        assert!(studio.ui.page_cache.pages.is_empty());
        Ok(())
    }
}
