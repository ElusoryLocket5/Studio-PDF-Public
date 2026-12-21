//! Start reading a candidate while the host independently checks it. At most
//! one private socket is outstanding and only for the current editing command.
use super::*;
use std::cell::RefCell;

enum Stage {
    Ready(PageReader, Weak<[u8]>, i32, Option<i32>),
    Waiting(Weak<[u8]>, i32, Incoming),
    Rendered(Weak<[u8]>, i32, Session<'static>, Box<Preview>),
}
thread_local! {
    static STAGE: RefCell<Option<Stage>> = const { RefCell::new(None) };
}

impl PageReader {
    pub fn movement_pending(&self) -> bool {
        STAGE.with_borrow(Option::is_some)
    }

    pub fn edit_scope<T>(&self, bytes: &Snapshot, page: Option<i32>, f: impl FnOnce() -> T) -> T {
        self.photo_scope(bytes, page, None, f)
    }

    pub fn photo_scope<T>(
        &self,
        bytes: &Snapshot,
        page: Option<i32>,
        source: Option<i32>,
        f: impl FnOnce() -> T,
    ) -> T {
        struct Reset(Option<Stage>);
        impl Drop for Reset {
            fn drop(&mut self) {
                // A failed check must also close the pending connection.
                STAGE.set(self.0.take());
            }
        }
        let _reset = page.filter(|_| bytes.len() >= 16 << 20).map(|p| {
            self.finish_preparation(bytes);
            Reset(STAGE.replace(Some(Stage::Ready(
                self.clone(),
                Arc::downgrade(bytes),
                p,
                source.filter(|&src| src != p),
            ))))
        });
        self.1.scope(|| crate::with_snapshot(bytes, f))
    }

    /// A discarded typing preview must not evict the committed revision,
    /// its undo checkpoints, or an active worker handling another gesture.
    pub fn draft_scope<T>(&self, data: &Snapshot, f: impl FnOnce() -> T) -> T {
        // This runs only on the draft thread. Let a just-opened document
        // finish preparing its index before deciding on a full rewrite.
        self.finish_preparation(data);
        self.1.scope(|| {
            crate::with_snapshot(data, || {
                let index = crate::pdf_depth::append::inspection(data);
                crate::pdf_depth::Checks::default().scope(|| {
                    if let Some(doc) = index {
                        crate::pdf_depth::append::keep(data, doc);
                    }
                    let result = f();
                    if let Some(key) = crate::pdf_depth::append::preview_key() {
                        if let Ok(mut pool) = self.0.lock() {
                            pool.draft = Some(key);
                        }
                    }
                    result
                })
            })
        })
    }

    /// Reuse structural facts only for the precise revision being written.
    /// Always reopen it with PDFium to check permissions and signatures.
    pub fn permits_save(&self, engine: &Engine, data: &Snapshot) -> Result<bool> {
        self.edit_scope(data, None, || {
            if !engine.allows_replacement(data)? {
                return Ok(false);
            }
            crate::pdf_depth::remember_savepoint(data)?;
            Ok(true)
        })
    }

    fn handoff(&self, before: &Snapshot, next: &Snapshot) -> Result<Option<Session<'static>>> {
        let Some(mut session) = self.take(before) else {
            return Ok(None);
        };
        session.send(&serde_json::to_vec(&Request::Revision)?)?;
        session.send(next)?;
        Ok(Some(session))
    }

    pub fn after_edit(
        &self,
        engine: &Engine,
        before: &Snapshot,
        next: &Snapshot,
        requested: i32,
    ) -> Result<(Self, Preview, i32)> {
        self.finish_edit(engine, before, next, requested, false)
    }

    /// Undo and Redo only restore revisions already accepted by this document.
    /// Rebuild the edit index in parallel with the isolated reader, as at open.
    pub fn restore_revision(
        &self,
        engine: &Engine,
        before: &Snapshot,
        next: &Snapshot,
        requested: i32,
    ) -> Result<(Self, Preview, i32)> {
        self.finish_edit(engine, before, next, requested, true)
    }

    fn finish_edit(
        &self,
        engine: &Engine,
        before: &Snapshot,
        next: &Snapshot,
        requested: i32,
        restored: bool,
    ) -> Result<(Self, Preview, i32)> {
        let reader = Self(Default::default(), self.1.clone());
        let eligible = eligible(engine, next);
        if eligible && restored {
            if crate::pdf_depth::append::revisit(before, next)? {
                if let Some(mut session) = self.take(before) {
                    if before.len() > next.len() {
                        session.send(&serde_json::to_vec(&Request::Rewind(next.len()))?)?;
                    } else {
                        session.send(&serde_json::to_vec(&Request::Append(before.len()))?)?;
                        session.send(&next[before.len()..])?;
                    }
                    reader.park(next, session);
                }
                let (view, page) = reader.navigation(engine, next, requested)?;
                return Ok((reader, view, page));
            }
            reader.prepare_edits(next);
        }
        if eligible && !restored && STAGE.with_borrow(|s| matches!(s, Some(Stage::Ready(..)))) {
            let key = self.0.lock().ok().and_then(|mut pool| pool.draft.take());
            if let Some(key) = key {
                key.confirm(engine, before, next)?;
            }
        }
        let stage = STAGE.take();
        if let Some(job) = stage.filter(|j| j.matches(next, requested)) {
            if eligible {
                let (session, mut preview, page, other) = job.finish(engine, next)?;
                if let Some((source, frame)) = other {
                    if let Ok(mut pool) = reader.0.lock() {
                        pool.transferred = Some((Arc::downgrade(next), source, frame));
                    }
                }
                preview.prepared.bind(next, page);
                reader.park(next, session);
                return Ok((reader, preview, page));
            }
        } else if eligible {
            if !restored && !crate::pdf_depth::append::indexed(next) {
                reader.prepare_edits(next);
            }
            if let Some(session) = self.handoff(before, next)? {
                reader.park(next, session);
            }
        }
        let (preview, page) = reader.navigation(engine, next, requested)?;
        Ok((reader, preview, page))
    }
}

fn eligible(engine: &Engine, data: &Snapshot) -> bool {
    (16 << 20..=MAX_INPUT).contains(&data.len()) && engine.1.borrow().is_empty()
}

// Only start a preview of the immutable serialized bytes. Font restoration,
// marks or group metadata can produce a *different* final allocation. Such
// a response is discarded and the final bytes are rendered normally.
pub(crate) fn stage(engine: &Engine, data: &Snapshot) -> Result<()> {
    stage_append(engine, &[], data)
}

pub(crate) fn stage_append(engine: &Engine, parent: &[u8], data: &Snapshot) -> Result<()> {
    if !eligible(engine, data) {
        return Ok(());
    }
    STAGE.with_borrow_mut(|slot| {
        let Some(Stage::Ready(reader, old, page, source)) = slot else {
            return Ok(());
        };
        let Some(before) = old.upgrade() else {
            return Ok(());
        };
        let reuse = if std::ptr::eq(parent, before.as_ref())
            && data.len() > parent.len()
            && data.len() - parent.len() <= crate::pdf_depth::append::MAX_PATCH
        {
            if let Some(mut session) = reader.take(&before) {
                session.send(&serde_json::to_vec(&Request::Append(parent.len()))?)?;
                session.send(&data[parent.len()..])?;
                Some(session)
            } else {
                None
            }
        } else {
            reader.handoff(&before, data)?
        };
        let (mut session, reused) = match reuse {
            Some(active) => (active, true),
            None => {
                let Some(fresh) = Session::start(engine, data, None)? else {
                    return Ok(());
                };
                (fresh, false)
            }
        };
        session.send(&serde_json::to_vec(&Request::Preview(
            *page,
            true,
            if source.is_some() && !parent.is_empty() {
                Frame::PhotoDrop
            } else {
                Frame::Full
            },
        ))?)?;
        *slot = Some(Stage::Waiting(
            Arc::downgrade(data),
            *page,
            Incoming::start(session, *page, *source, reused)?,
        ));
        Ok(())
    })
}

impl Stage {
    fn matches(&self, bytes: &[u8], page: i32) -> bool {
        match self {
            Self::Ready(..) => false,
            Self::Waiting(id, at, ..) | Self::Rendered(id, at, ..) => {
                *at == page && id.strong_count() > 0 && std::ptr::eq(id.as_ptr(), bytes)
            }
        }
    }

    fn finish(self, engine: &Engine, next: &[u8]) -> Result<Finished> {
        match self {
            Self::Waiting(_, page, pending) => pending.finish(engine, next, page),
            Self::Rendered(_, page, session, preview) => Ok((session, *preview, page, None)),
            Self::Ready(..) => Err(BAD.into()),
        }
    }
}

type Neighbour = Option<(i32, Box<Preview>)>;
type Finished = (Session<'static>, Preview, i32, Neighbour);

// Receive while the host compares both full-resolution backgrounds. Waiting
// until after verification can leave the isolated reader blocked on the socket.
// Keep the original deadline and allow cancellation to close a partial frame.
struct Incoming {
    abort: Option<UnixStream>,
    task: Option<std::thread::JoinHandle<std::result::Result<Finished, ReadError>>>,
}

enum ReadError {
    Retry(Instant),
    Failed(String, Option<crate::Incident>),
}
impl Incoming {
    fn start(
        mut session: Session<'static>,
        page: i32,
        source: Option<i32>,
        reused: bool,
    ) -> Result<Self> {
        let abort = session.connection.io.try_clone()?;
        let task = std::thread::Builder::new()
            .name("PDF photo frames".into())
            .spawn(move || {
                let receive = |session: &mut Session<'static>| -> Result<_> {
                    let reply = session.receive(META, false)?;
                    let response = serde_json::from_slice::<Reply>(&reply)?
                        .result(&Request::Preview(page, true, Frame::Full))?;
                    let (p, actual) = session.read_preview(response, page, true)?;
                    let other = if let Some(n) = source {
                        session.retry_until = Some(session.deadline);
                        let response =
                            session.request(Request::Preview(n, false, Frame::Neighbour))?;
                        let (frame, at) = session.read_preview(response, n, false)?;
                        if at != n {
                            return Err(BAD.into());
                        }
                        Some((n, Box::new(frame)))
                    } else {
                        None
                    };
                    Ok((p, actual, other))
                };
                match receive(&mut session) {
                    Ok((p, at, other)) => Ok((session, p, at, other)),
                    Err(error) if reused && error.is::<MemoryLimit>() => {
                        Err(ReadError::Retry(session.deadline))
                    }
                    Err(error) => Err(ReadError::Failed(
                        error.to_string(),
                        crate::Incident::from_error(error.as_ref()),
                    )),
                }
            })?;
        Ok(Self {
            abort: Some(abort),
            task: Some(task),
        })
    }

    fn finish(mut self, engine: &Engine, next: &[u8], page: i32) -> Result<Finished> {
        let reply = self.task.take().ok_or(BAD)?.join().map_err(|_| BAD)?;
        self.abort.take();
        match reply {
            Ok(out) => Ok(out),
            // Same single retry as a normal navigation read. The other page
            // will be requested normally if it hasn't been prefetched.
            Err(ReadError::Retry(end)) => {
                if Instant::now() >= end {
                    return Err(MemoryLimit.into());
                }
                let mut session =
                    Session::connect(engine, next, None, None, Some(end))?.ok_or(BAD)?;
                let (p, actual) = session.preview(page, true)?;
                Ok((session, p, actual, None))
            }
            Err(ReadError::Failed(text, Some(code))) => Err(code.classify(text)),
            Err(ReadError::Failed(text, None)) => Err(text.into()),
        }
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        if let Some(socket) = self.abort.take() {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        if let Some(task) = self.task.take() {
            let _ = task.join();
        }
    }
}

// Use the isolated reader's display_bitmap once, both for comparison against
// the independent reference and for the final view. Never use a thumbnail,
// an old page or a response from before a font/metadata rewrite.
pub(crate) fn staged_pixels<T>(
    engine: &Engine,
    bytes: &[u8],
    page: i32,
    inspect: impl FnOnce([usize; 2], &[u8]) -> T,
) -> Result<Option<T>> {
    STAGE.with_borrow_mut(|slot| {
        if !slot.as_ref().is_some_and(|job| job.matches(bytes, page)) {
            return Ok(None);
        }
        let job = slot.take().ok_or(BAD)?;
        let id = match &job {
            Stage::Waiting(id, ..) | Stage::Rendered(id, ..) => id.clone(),
            Stage::Ready(..) => return Err(BAD.into()),
        };
        let (session, preview, actual, _) = job.finish(engine, bytes)?;
        if actual != page {
            return Err(BAD.into());
        }
        let result = inspect(preview.size, &preview.rgba);
        *slot = Some(Stage::Rendered(id, page, session, Box::new(preview)));
        Ok(Some(result))
    })
}

#[test]
fn staged_frame_is_private_to_the_exact_page_revision_and_edit() -> Result<()> {
    let reader = PageReader::default();
    let source: Snapshot = vec![0; 16 << 20].into();
    let output: Snapshot = vec![3; 42].into();
    let other: Snapshot = output.as_ref().into();
    let (io, _peer) = UnixStream::pair()?;
    let child = Command::new("/bin/sleep").arg("20").spawn()?;
    let session = Session {
        connection: Connection { io, child },
        cancel: None,
        retry_until: None,
        deadline: Instant::now() + Duration::from_secs(2),
    };
    reader.edit_scope(&source, Some(1), || {
        assert!(reader.movement_pending());
        let job = Stage::Waiting(
            Arc::downgrade(&output),
            1,
            Incoming::start(session, 1, None, true).unwrap(),
        );
        assert!(job.matches(&output, 1));
        assert!(!job.matches(&output, 2));
        assert!(!job.matches(&output[..41], 1));
        assert!(!job.matches(&other, 1));
        // Simulate abandoning the edit before the host accepts the pixels.
        STAGE.set(Some(job));
    });
    assert!(!reader.movement_pending());
    assert_eq!(Arc::strong_count(&source), 1);
    Ok(())
}
