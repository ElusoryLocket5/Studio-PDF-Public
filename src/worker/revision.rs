//! Start reading a candidate while the host independently checks it. At most
//! one private socket is outstanding and only for the current editing command.
use super::*;
use std::cell::RefCell;

enum Stage {
    Ready(PageReader, Weak<[u8]>, i32),
    Waiting(Weak<[u8]>, i32, Session<'static>, bool),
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
        struct Reset(Option<Stage>);
        impl Drop for Reset {
            fn drop(&mut self) {
                // A failed check must also close the pending connection.
                STAGE.set(self.0.take());
            }
        }
        let _reset = page.filter(|_| bytes.len() >= 16 << 20).map(|p| {
            self.finish_preparation(bytes);
            Reset(STAGE.replace(Some(Stage::Ready(self.clone(), Arc::downgrade(bytes), p))))
        });
        self.1.scope(|| crate::with_snapshot(bytes, f))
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
        let reader = Self(Default::default(), self.1.clone());
        let eligible = eligible(engine, next);
        let stage = STAGE.take();
        if let Some(job) = stage.filter(|j| j.matches(next, requested)) {
            if eligible {
                let (session, mut preview, page) = job.finish(engine, next)?;
                preview.prepared.bind(next, page);
                reader.park(next, session);
                return Ok((reader, preview, page));
            }
        } else if eligible {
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
    if !eligible(engine, data) {
        return Ok(());
    }
    STAGE.with_borrow_mut(|slot| {
        let Some(Stage::Ready(reader, old, page)) = slot else {
            return Ok(());
        };
        let Some(before) = old.upgrade() else {
            return Ok(());
        };
        let (mut session, reused) = match reader.handoff(&before, data)? {
            Some(active) => (active, true),
            None => {
                let Some(fresh) = Session::start(engine, data, None)? else {
                    return Ok(());
                };
                (fresh, false)
            }
        };
        session.send(&serde_json::to_vec(&Request::Preview(*page, true))?)?;
        *slot = Some(Stage::Waiting(Arc::downgrade(data), *page, session, reused));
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

    fn finish(self, engine: &Engine, next: &[u8]) -> Result<(Session<'static>, Preview, i32)> {
        let (page, mut session, reused) = match self {
            Self::Waiting(_, page, session, reused) => (page, session, reused),
            Self::Rendered(_, page, session, preview) => return Ok((session, *preview, page)),
            Self::Ready(..) => return Err(BAD.into()),
        };
        let receive = |worker: &mut Session<'_>| -> Result<_> {
            let reply = worker.receive(META, false)?;
            let response =
                serde_json::from_slice::<Reply>(&reply)?.result(&Request::Preview(page, true))?;
            worker.read_preview(response, page, true)
        };
        let (preview, actual) = match receive(&mut session) {
            // Same single retry and deadline as a normal navigation read.
            Err(error) if reused && error.is::<MemoryLimit>() => {
                let end = session.deadline;
                drop(session);
                if Instant::now() >= end {
                    return Err(error);
                }
                session = Session::connect(engine, next, None, None, Some(end))?.ok_or(BAD)?;
                session.preview(page, true)?
            }
            result => result?,
        };
        Ok((session, preview, actual))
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
        let (session, preview, actual) = job.finish(engine, bytes)?;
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
        let job = Stage::Waiting(Arc::downgrade(&output), 1, session, true);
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
