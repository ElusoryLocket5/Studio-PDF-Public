//! Start reading a candidate while the host independently checks it. At most
//! one private socket is outstanding and only for the current editing command.
use super::*;
use std::cell::RefCell;

enum Stage {
    Ready(PageReader, Weak<[u8]>, i32),
    Waiting(Weak<[u8]>, i32, Session<'static>, bool),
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
        if let Some(Stage::Waiting(id, page, mut session, reused)) = STAGE.take() {
            if eligible && page == requested && id.ptr_eq(&Arc::downgrade(next)) {
                let receive = |worker: &mut Session<'_>| -> Result<_> {
                    let reply = worker.receive(META, false)?;
                    let response = serde_json::from_slice::<Reply>(&reply)?
                        .result(&Request::Preview(page, true))?;
                    worker.read_preview(response, page, true)
                };
                let (mut preview, page) = match receive(&mut session) {
                    // Same single retry and deadline as a normal navigation read.
                    Err(error) if reused && error.is::<MemoryLimit>() => {
                        let end = session.deadline;
                        drop(session);
                        if Instant::now() >= end {
                            return Err(error);
                        }
                        session =
                            Session::connect(engine, next, None, None, Some(end))?.ok_or(BAD)?;
                        session.preview(page, true)?
                    }
                    result => result?,
                };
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
