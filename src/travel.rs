//! Build history and paste results off the event thread. No part of the current
//! revision is changed until a matching page and reader are ready.
use super::*;
use std::collections::VecDeque;
use std::sync::{mpsc, Weak};
use studio_pdf::worker::PageReader;

struct Ready {
    history: History,
    page: i32,
    view: View,
    reader: PageReader,
    message: String,
}

type Reply = std::result::Result<Ready, (String, Option<studio_pdf::Incident>)>;

pub(super) struct Job {
    rx: mpsc::Receiver<Reply>,
    tab: u64,
    revision: u64,
    page: i32,
    data: Weak<[u8]>,
    queue: VecDeque<Action>,
    draw: &'static str,
    rotating: bool,
}

fn interrupted() -> String {
    studio_pdf::localized!("La pagina è cambiata. Operazione annullata." => "The page changed. Operation cancelled.")
}

impl Studio {
    pub(super) fn start_revision(&mut self, ctx: &Context, action: &Action) -> Result<bool> {
        let turn = match action {
            Action::Cmd(cmd) => commands::page_rotation(cmd).filter(|_| self.can_rotate_page()),
            _ => None,
        };
        if (turn.is_none() && !matches!(action, Action::Paste | Action::Undo | Action::Redo))
            || self.ui.empty
            || self.ui.home
            || self.ui.compare
            || self.edit.is_some()
            || self.ui.photo_editor.is_some()
            || self.opening_busy()
            || self
                .view
                .as_ref()
                .is_none_or(|v| v.encrypted || v.read_only)
        {
            return Ok(false);
        }
        let doc = self.current();
        let data = doc.history.current().clone();
        if data.len() < 16 << 20 || doc.locked {
            return Ok(false);
        }
        let undo = matches!(action, Action::Undo);
        let clip = match action {
            Action::Paste if self.modify => {
                Some(self.clip.clone().ok_or("Appunti interni vuoti.")?)
            }
            Action::Undo if doc.history.can_undo() => None,
            Action::Redo if doc.history.can_redo() => None,
            _ if turn.is_some() => None,
            _ => return Ok(false),
        };
        let draw = if clip.is_none() && commands::repeatable(self.ui.draw) {
            self.ui.draw
        } else {
            ""
        };
        let saved = doc.saved.clone();
        let mut history = doc.history.clone();
        let page = doc.page;
        let reader = self.ui.page_cache.reader.clone();
        let context = ctx.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let job = Job {
            rx,
            tab: doc.id,
            revision: doc.revision,
            page,
            data: Arc::downgrade(&data),
            queue: VecDeque::new(),
            draw,
            rotating: turn.is_some(),
        };
        std::thread::Builder::new().name("Revisione PDF".into()).spawn(move||{
            let run=|| -> Result<Ready>{
                let engine=Engine::load(&library()?)?;
                let restoring = turn.is_none() && clip.is_none();
                reader.edit_scope(&data,(!restoring).then_some(page),||{
                let message=if let Some(op)=turn{
                    let next=engine.page_op(&data,page,op)?;
                    history.apply_move(next,&saved);
                    commands::page_rotated()
                }else if let Some(sel)=clip{
                    let next=engine.paste(&data,page,&sel,studio_pdf::Offset{x:12.,y:-12.})?;
                    history.apply(next);
                    studio_pdf::localized!("Oggetti incollati: {}. Seleziona l'immagine per spostarla." => "Pasted {} objects. Select the image to move it.",sel.count())
                }else{
                    if !history.navigate(undo,&saved){return Err(interrupted().into());}
                    if undo{crate::language::tr("Modifica annullata.")}else{crate::language::tr("Modifica ripetuta.")}.to_owned()
                };
                let next=history.current();
                let (reader,preview,page)=if restoring {
                    reader.restore_revision(&engine,&data,next,page)?
                }else {
                    reader.after_edit(&engine,&data,next,page)?
                };
                let view=View::from_preview(&context,&engine,next,page,preview);
                Ok(Ready{history,page,view,reader,message})
                })
            };
            let _=tx.send(run().map_err(|e|(e.to_string(),studio_pdf::Incident::from_error(e.as_ref()))));
            context.request_repaint();
        })?;
        self.travel = Some(job);
        self.pause_update_installation();
        self.error = false;
        ctx.request_repaint();
        Ok(true)
    }

    pub(super) fn during_revision(&mut self, ctx: &Context, action: Action) -> Result<()> {
        let job = self.travel.as_mut().unwrap();
        match action {
            Action::Clear => self.travel = None,
            Action::Save
            | Action::SaveAs
            | Action::SaveCopy
            | Action::Close
            | Action::Page(_)
            | Action::Home
            | Action::Switch(_)
            | Action::Undo
            | Action::Redo
            | Action::Paste
            | Action::Cmd("rotpage" | "rotpage-left" | "rotpage-half")
                if job.queue.len() < 64
                    && job.queue.iter().all(|a| {
                        matches!(
                            a,
                            Action::Undo
                                | Action::Redo
                                | Action::Paste
                                | Action::Cmd("rotpage" | "rotpage-left" | "rotpage-half")
                        )
                    }) =>
            {
                job.queue.push_back(action)
            }
            _ => {
                self.status = studio_pdf::localized!("Aggiornamento della pagina in corso…" => "Updating the page…")
            }
        }
        ctx.request_repaint();
        Ok(())
    }

    pub(super) fn poll_revision(&mut self, ctx: &Context) -> Result<()> {
        let Some(job) = self.travel.as_ref() else {
            return Ok(());
        };
        let reply = job.rx.try_recv();
        if matches!(reply, Err(mpsc::TryRecvError::Empty)) {
            ctx.request_repaint_after(std::time::Duration::from_millis(32));
            return Ok(());
        }
        let job = self.travel.take().unwrap();
        let doc = &mut self.docs[self.active];
        if job.tab != doc.id
            || job.revision != doc.revision
            || job.page != doc.page
            || !job.data.ptr_eq(&Arc::downgrade(doc.history.current()))
        {
            return Err(interrupted().into());
        }
        let ready = match reply {
            Ok(Ok(out)) => out,
            Ok(Err((message, category))) => {
                return Err(match category {
                    Some(code) => code.classify(message),
                    None => message.into(),
                })
            }
            Err(_) => return Err(interrupted().into()),
        };
        doc.history = ready.history;
        if job.rotating {
            self.ui.upright = false;
        }
        self.finish_view(ready.page, ready.view, ready.reader, &ready.message);
        self.ui.draw = job.draw;
        for action in job.queue {
            self.action(ctx, action)?;
        }
        Ok(())
    }
}
