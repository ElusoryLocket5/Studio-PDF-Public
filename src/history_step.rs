//! A reversible edit between two adjacent immutable snapshots. Keep the
//! original whole snapshot for discontinuous rewrites and small documents.
use super::Snapshot;
use std::sync::Arc;

type Block = (usize, Box<[u8]>);

#[derive(Clone)]
pub(super) enum Step {
    Whole(Snapshot),
    Blocks {
        source: usize,
        target: usize,
        changed: Arc<[Block]>,
    },
}

const BLOCK: usize = 16 * 1024;
const MAX_DELTA: usize = 8 << 20;

impl Step {
    pub(super) fn between(previous: Snapshot, current: &Snapshot) -> Self {
        let source = current.len();
        let target = previous.len();
        let longer = source.max(target);
        if source.min(target) < 16 << 20
            || longer > crate::worker::MAX_INPUT
            || source.abs_diff(target) > MAX_DELTA
        {
            return Self::Whole(previous);
        }
        let mut changed = Vec::new();
        let mut size = 0;
        let first = if crate::pdf_depth::append::extension(&previous, current) {
            target / BLOCK * BLOCK
        } else {
            0
        };
        for offset in (first..longer).step_by(BLOCK) {
            let end = (offset + BLOCK).min(longer);
            let block = |data: &Snapshot| offset.min(data.len())..end.min(data.len());
            let left = &previous[block(&previous)];
            let right = &current[block(current)];
            if left == right {
                continue;
            }
            size += end - offset;
            if size > MAX_DELTA {
                return Self::Whole(previous);
            }
            // XOR is its own inverse. A short last block is zero extended.
            let mut delta = vec![0; end - offset];
            delta[..left.len()].copy_from_slice(left);
            for (dest, byte) in delta.iter_mut().zip(right) {
                *dest ^= byte;
            }
            changed.push((offset, delta.into_boxed_slice()));
        }
        Self::Blocks {
            source,
            target,
            changed: changed.into(),
        }
    }

    pub(super) fn cost(&self) -> usize {
        match self {
            Self::Whole(s) => s.len(),
            Self::Blocks { changed, .. } => {
                changed.iter().map(|(_, data)| data.len()).sum::<usize>()
                    + changed.len() * std::mem::size_of::<(usize, Box<[u8]>)>()
                    + std::mem::size_of::<Self>()
            }
        }
    }

    // Only History can push/pop these steps. Trimming always removes a
    // prefix, so a delta is never replayed on an unrelated revision.
    pub(super) fn swap(self, current: &mut Snapshot) -> Self {
        match self {
            Self::Whole(before) => Self::Whole(std::mem::replace(current, before)),
            Self::Blocks {
                source,
                target,
                changed,
            } => {
                debug_assert_eq!(source, current.len());
                let overlap = source.min(target);
                let mut next = crate::image_move::snapshot::extend(
                    &current[..overlap],
                    &vec![0; target - overlap],
                )
                .expect("bounded history step");
                let dest = Arc::get_mut(&mut next).expect("new snapshot");
                for (offset, block) in changed.iter() {
                    if let Some(tail) = dest.get_mut(*offset..) {
                        for (dst, byte) in tail.iter_mut().zip(block) {
                            *dst ^= byte;
                        }
                    }
                }
                *current = next;
                Self::Blocks {
                    source: target,
                    target: source,
                    changed,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::History;
    #[test]
    fn incremental_moves_keep_the_savepoint_across_a_full_rewrite() {
        let base: Snapshot = vec![3; 16 << 20].into();
        let mut history = History::new(base.clone());
        for v in [4, 5] {
            let mut next = history.current().to_vec();
            next.extend_from_slice(&[v; 400]);
            history.apply_move(next.into(), &base);
        }
        let rewritten: Snapshot = vec![7; 16 << 20].into();
        history.apply_move(rewritten.clone(), &base);
        history.trim(base.len() + 128 * 1024, 64);
        for _ in 0..3 {
            assert!(history.navigate(true, &base));
        }
        assert!(Arc::ptr_eq(history.current(), &base));
        for _ in 0..3 {
            assert!(history.navigate(false, &base));
        }
        assert!(history.current() == &rewritten);
    }

    #[test]
    fn large_moves_round_trip_through_growth_truncation_and_branching() {
        let base: Snapshot = vec![42u8; (16 << 20) + 3].into();
        let mut h = History::new(base.clone());
        let mut expected = vec![base.clone()];
        for (i, len) in [
            base.len() + BLOCK + 7,
            base.len() - 1,
            base.len() + 3,
            base.len(),
        ]
        .into_iter()
        .enumerate()
        {
            let mut v = vec![42; len];
            v[0] = i as u8;
            v[BLOCK - 1..BLOCK + 2].fill(i as u8);
            v[len - 1] = i as u8;
            let data: Snapshot = v.into();
            h.apply_move(data.clone(), &base);
            expected.push(data);
        }
        assert!(h.undo.iter().map(Step::cost).sum::<usize>() < base.len() + 512 * 1024);
        for prev in expected.iter().rev().skip(1) {
            assert!(h.undo());
            assert!(h.current() == prev);
        }
        assert!(Arc::ptr_eq(h.current(), &base));
        for next in expected.iter().skip(1) {
            assert!(h.redo());
            assert!(h.current() == next);
        }
        assert!(h.undo());
        h.apply_move(expected[1].clone(), &base);
        assert!(!h.can_redo());
        assert!(h.undo());
        assert!(h.current() == &expected[3]);
        assert!(matches!(
            Step::between(vec![0u8; base.len()].into(), &base),
            Step::Whole(_)
        ));
    }
}
