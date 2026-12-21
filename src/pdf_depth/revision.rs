//! Reuse only the syntax of identical, successfully inspected content streams.
//! Each revision still validates the file, resolves resources and walks its own
//! execution graph. No cache entries travel over the worker socket.
use super::{Budget, Result, LIMIT};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

type Digest256 = [u8; 32];

// A structural check can hash the same large output several times. On macOS
// CommonCrypto provides the platform implementation on both architectures.
pub(super) fn digest(data: &[u8]) -> Digest256 {
    #[cfg(target_os = "macos")]
    if let Ok(len) = u32::try_from(data.len()) {
        unsafe extern "C" {
            fn CC_SHA256(data: *const u8, len: u32, md: *mut u8) -> *mut u8;
        }
        let mut out = [0; 32];
        // SAFETY: len is exact, both slices outlive the synchronous call and
        // CC_SHA256 writes precisely 32 bytes into the provided output.
        if unsafe { CC_SHA256(data.as_ptr(), len, out.as_mut_ptr()) } == out.as_mut_ptr() {
            return out;
        }
    }
    Sha256::digest(data).into()
}

type Calls = Vec<Vec<u8>>;
#[derive(Ord, PartialOrd, PartialEq, Eq)]
enum StreamKey {
    Whole(Digest256, [u8; 8]),
    Original(Digest256, usize, usize, [u8; 8]),
}

// Only the immutable initial prefix is shared by all descendants. Siblings
// can have different bytes at the very same offset after that prefix.
#[derive(Clone, Copy)]
pub(super) struct Prefix {
    digest: Digest256,
    len: usize,
}

thread_local! {
    static PREFIX: std::cell::Cell<Option<(Prefix,usize)>>=const{std::cell::Cell::new(None)};
}

impl Prefix {
    pub(super) fn new(bytes: &[u8], digest: Digest256) -> Self {
        Self {
            digest,
            len: bytes.len(),
        }
    }
    pub(super) fn inspect<T>(self, bytes: &[u8], read: impl FnOnce() -> T) -> T {
        struct Restore(Option<(Prefix, usize)>);
        impl Drop for Restore {
            fn drop(&mut self) {
                PREFIX.set(self.0.take());
            }
        }
        let _restore = Restore(
            PREFIX.replace((self.len <= bytes.len()).then_some((self, bytes.as_ptr() as usize))),
        );
        read()
    }
}

fn stream_key(payload: &[u8], recipe: [u8; 8]) -> StreamKey {
    if let Some((prefix, base)) = PREFIX.get() {
        if let Some(offset) = (payload.as_ptr() as usize).checked_sub(base) {
            if offset
                .checked_add(payload.len())
                .is_some_and(|end| end <= prefix.len)
            {
                return StreamKey::Original(prefix.digest, offset, payload.len(), recipe);
            }
        }
    }
    StreamKey::Whole(digest(payload), recipe)
}
struct Cost {
    bytes: usize,
    tokens: usize,
    calls: Calls,
}
#[derive(Default)]
struct Facts {
    base: Option<super::append::Base>,
    rewind: VecDeque<super::append::Checkpoint>,
    checked: VecDeque<Digest256>,
    photos: Option<(Digest256, Arc<crate::image_move::cache::Index>)>,
    streams: BTreeMap<StreamKey, Cost>,
    size: usize,
}
#[derive(Default, Clone)]
pub(crate) struct Checks(Arc<Mutex<Facts>>);

thread_local! {
    static CURRENT: RefCell<Option<Checks>> = const { RefCell::new(None) };
}

impl Checks {
    pub(crate) fn scope<T>(&self, f: impl FnOnce() -> T) -> T {
        struct Reset(Option<Checks>);
        impl Drop for Reset {
            fn drop(&mut self) {
                CURRENT.set(self.0.take());
            }
        }
        let _reset = Reset(CURRENT.replace(Some(self.clone())));
        f()
    }

    pub(crate) fn prepare(&self, bytes: &crate::Snapshot) {
        self.scope(|| {
            super::with_snapshot(bytes, || {
                // Callers only schedule this for unprotected, editable snapshots.
                if let Ok(Some((mut doc, input))) = super::validated_index(bytes, None) {
                    if crate::font_resources::clean_for_append(&mut doc).is_ok() {
                        if super::append::eligible(bytes, &doc) {
                            super::append::keep(bytes, doc);
                        } else {
                            cache_photos(bytes, &doc, Some(input));
                        }
                    }
                }
            })
        })
    }
}

pub(super) fn checkpoints<T>(
    f: impl FnOnce(&mut VecDeque<super::append::Checkpoint>) -> T,
) -> Option<T> {
    let cache = CURRENT.with_borrow(Clone::clone)?;
    let mut facts = cache.0.lock().ok()?;
    Some(f(&mut facts.rewind))
}

pub(super) fn with_base<T>(f: impl FnOnce(&mut Option<super::append::Base>) -> T) -> Option<T> {
    let cache = CURRENT.with_borrow(Clone::clone)?;
    let mut facts = cache.0.lock().ok()?;
    Some(f(&mut facts.base))
}

pub(super) fn checked(id: Digest256) -> bool {
    CURRENT.with_borrow(|slot| {
        slot.as_ref()
            .is_some_and(|c| c.0.lock().is_ok_and(|f| f.checked.contains(&id)))
    })
}

// A fresh thread handles the next gesture. Share only exact digests of
// completely checked, unprotected revisions within this one reader family.
pub(super) fn remember(id: Digest256) {
    CURRENT.with_borrow(|slot| {
        if let Some(cache) = slot {
            if let Ok(mut facts) = cache.0.lock() {
                facts.checked.retain(|v| *v != id);
                facts.checked.truncate(3);
                facts.checked.push_front(id);
            }
        }
    });
}

// This host-only hint is tied to exactly one fully inspected revision.
// Never keep an old PDF allocation alive or reuse data across readers.
pub(crate) fn cache_photos(bytes: &[u8], doc: &lopdf::Document, input: Option<&[u8]>) {
    if bytes.len() < 16 << 20 {
        return;
    }
    let Some(cache) = CURRENT.with_borrow(Clone::clone) else {
        return;
    };
    let Ok((id, true)) = super::key(bytes) else {
        return;
    };
    let photos =
        crate::image_move::cache::Index::capture(bytes, doc, input).map(|p| (id, Arc::new(p)));
    if let Ok(mut facts) = cache.0.lock() {
        facts.photos = photos;
    };
}

pub(crate) fn photo_index(bytes: &[u8]) -> Option<Arc<crate::image_move::cache::Index>> {
    let cache = CURRENT.with_borrow(Clone::clone)?;
    let (id, true) = super::key(bytes).ok()? else {
        return None;
    };
    let facts = cache.0.lock().ok()?;
    let (key, photos) = facts.photos.as_ref()?;
    (*key == id).then(|| photos.clone())
}

pub(super) fn inspect(
    payload: &[u8],
    filters: &[&[u8]],
    budget: &mut Budget,
    decode: impl FnOnce(&mut Budget) -> Result<Calls>,
) -> Result<Calls> {
    let Some(cache) = CURRENT.with_borrow(Clone::clone) else {
        return decode(budget);
    };
    if (payload.len() < 512 && filters.is_empty()) || filters.len() > 8 {
        return decode(budget);
    }
    let mut recipe = [0; 8];
    for (slot, &filter) in recipe.iter_mut().zip(filters) {
        *slot = match filter {
            b"FlateDecode" | b"Fl" => 1,
            b"ASCII85Decode" | b"A85" => 2,
            _ => return decode(budget),
        };
    }
    let key = stream_key(payload, recipe);
    if let Ok(facts) = cache.0.lock() {
        if let Some(cost) = facts.streams.get(&key) {
            // Charge all intermediate decodings as well as the final tokens.
            budget.remaining = budget.remaining.checked_sub(cost.bytes).ok_or(LIMIT)?;
            budget.tokens = budget.tokens.checked_sub(cost.tokens).ok_or(LIMIT)?;
            return Ok(cost.calls.clone());
        }
    }
    let (left, tokens) = (budget.remaining, budget.tokens);
    let calls = decode(budget)?;
    // Retain resource names only, never raw page data, images or decoded text.
    let size = 256 + calls.iter().map(|name| 48 + name.len()).sum::<usize>();
    if size <= 64 * 1024 {
        if let Ok(mut facts) = cache.0.lock() {
            if facts.size + size <= 4 * 1024 * 1024 && facts.streams.len() < 8192 {
                facts.size += size;
                facts.streams.insert(
                    key,
                    Cost {
                        bytes: left - budget.remaining,
                        tokens: tokens - budget.tokens,
                        calls: calls.clone(),
                    },
                );
            }
        }
    }
    Ok(calls)
}

#[cfg(test)]
mod tests {
    use super::super::{before_pdfium, commands};
    use super::*;
    use lopdf::{dictionary, Stream};
    use std::io::Write;

    #[test]
    fn sibling_edits_never_reuse_calls_outside_the_immutable_prefix() {
        let start = b"q /A Do Q";
        let a = [start.as_slice(), b" /B Do"].concat();
        let b = [start.as_slice(), b" /C Do"].concat();
        let prefix = Prefix::new(start, digest(start));
        let key = |input: &[u8], range: std::ops::Range<usize>| {
            prefix.inspect(input, || stream_key(&input[range], [0; 8]))
        };
        assert!(key(&a, 0..9) == key(&b, 0..9));
        assert!(key(&a, 9..a.len()) != key(&b, 9..b.len()));
        assert!(key(&a, 1..a.len()) != key(&b, 1..b.len()));
        assert!(key(&a, 0..8) != key(&b, 0..9));
        assert!(key(&a, 0..9) != stream_key(start, [0; 8]));
    }

    #[test]
    fn native_hash_matches_sha256_on_empty_and_unaligned_inputs() {
        let data = (0..100_001).map(|i| (i * 27) as u8).collect::<Vec<_>>();
        for size in [0, 3, 63, 64, 65, 16_384, 100_000] {
            let bytes = &data[1..size + 1];
            assert_eq!(digest(bytes), <Digest256>::from(Sha256::digest(bytes)));
        }
    }

    #[test]
    fn repeated_streams_charge_full_work_and_recheck_filters() -> Result<()> {
        let checks = Checks::default();
        let data = b"q /Box Do Q ".repeat(120);
        let mut writer = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
        writer.write_all(&data)?;
        let payload = writer.finish()?;
        let mut stream = Stream::new(dictionary! {"Filter"=>"FlateDecode"}, Vec::new());
        checks.scope(|| -> Result<()> {
            let mut first = Budget::new();
            let calls = commands(&stream, &payload, &mut first)?;
            assert_eq!(calls.len(), 120);
            assert_eq!(checks.0.lock().unwrap().streams.len(), 1);
            let mut second = Budget::new();
            assert_eq!(commands(&stream, &payload, &mut second)?, calls);
            assert_eq!(
                (second.tokens, second.remaining),
                (first.tokens, first.remaining)
            );
            let mut short = Budget::new();
            short.remaining = data.len() - 1;
            assert!(commands(&stream, &payload, &mut short).is_err());
            let mut short = Budget::new();
            short.tokens = 1;
            assert!(commands(&stream, &payload, &mut short).is_err());
            let mut altered = payload.clone();
            altered[0] ^= 0xff;
            assert!(commands(&stream, &altered, &mut Budget::new()).is_err());
            stream
                .dict
                .set("DecodeParms", dictionary! {"Predictor"=>12});
            assert!(commands(&stream, &payload, &mut Budget::new()).is_err());
            stream.dict.remove(b"DecodeParms");
            stream.dict.set("Filter", "Unsupported");
            assert!(commands(&stream, &payload, &mut Budget::new()).is_err());
            assert_eq!(checks.0.lock().unwrap().streams.len(), 1);
            Ok(())
        })?;
        CURRENT.with_borrow(|slot| assert!(slot.is_none()));
        Ok(())
    }

    #[test]
    fn cached_operators_are_resolved_against_current_resources() -> Result<()> {
        let mut body = b"/A Do".to_vec();
        body.resize(900, b' ');
        let mut doc = lopdf::Document::load_mem(&super::super::tests::pdf(&body, true))?;
        let id = doc
            .objects
            .iter()
            .find_map(|(&k, v)| {
                v.as_stream()
                    .ok()
                    .filter(|s| {
                        s.dict.get(b"Subtype").and_then(|v| v.as_name()).ok() == Some(b"Form")
                    })
                    .map(|_| k)
            })
            .unwrap();
        doc.get_object_mut(id)?
            .as_stream_mut()?
            .dict
            .set("Resources", dictionary! {});
        let mut valid = Vec::new();
        doc.save_to(&mut valid)?;
        let checks = Checks::default();
        checks.scope(|| before_pdfium(&valid))?;
        assert!(!checks.0.lock().unwrap().streams.is_empty());
        doc.get_object_mut(id)?
            .as_stream_mut()?
            .dict
            .remove(b"Resources");
        let mut changed = Vec::new();
        doc.save_to(&mut changed)?;
        let err = checks.scope(|| before_pdfium(&changed)).unwrap_err();
        assert_eq!(err.to_string(), super::super::CYCLE);
        Ok(())
    }

    #[test]
    fn recent_checks_follow_the_reader_across_threads_but_never_changed_bytes() -> Result<()> {
        let checks = Checks::default();
        let data = super::super::tests::pdf(b"q Q", false);
        let id = digest(&data);
        checks.scope(|| before_pdfium(&data))?;
        let next = checks.clone();
        std::thread::spawn(move || {
            assert!(!checked(id));
            next.scope(|| {
                assert!(checked(id));
                let mut changed = data;
                changed.push(b' ');
                assert!(!checked(digest(&changed)));
                let invalid = b"<<".repeat(65);
                assert!(before_pdfium(&invalid).is_err());
                assert!(!checked(digest(&invalid)));
                for i in 0..4 {
                    remember(digest(&[i]));
                }
                assert!(!checked(id));
            });
        })
        .join()
        .unwrap();
        assert_eq!(checks.0.lock().unwrap().checked.len(), 4);
        Ok(())
    }

    #[test]
    fn sparse_arrays_still_charge_every_token_and_track_nested_calls() -> Result<()> {
        use super::super::syntax;
        let mut data = b"[ ".to_vec();
        data.extend(b"null ".repeat(8192));
        data.extend_from_slice(b"% next\n null [null null /F Do] ] /X Do");
        let mut full = Budget::new();
        let calls = syntax(&data, false, &mut full)?;
        assert_eq!(calls, vec![b"X".to_vec()]);
        let used = Budget::new().tokens - full.tokens;
        assert_eq!(used, 8192 + 11);
        let mut short = Budget::new();
        short.tokens = used - 1;
        assert!(syntax(&data, false, &mut short).is_err());
        Ok(())
    }

    #[test]
    fn bounded_stream_cache_falls_back_to_decoding() -> Result<()> {
        let checks = Checks::default();
        checks.0.lock().unwrap().size = 4 << 20;
        checks.scope(|| {
            for _ in 0..2 {
                let payload = b"q /Test Do Q ".repeat(80);
                let calls = commands(
                    &Stream::new(dictionary! {}, Vec::new()),
                    &payload,
                    &mut Budget::new(),
                )?;
                assert_eq!(calls.len(), 80);
            }
            assert!(checks.0.lock().unwrap().streams.is_empty());
            Ok(())
        })
    }
}
