//! Allocate a single immutable snapshot. The application maps large buffers
//! page-aligned on macOS, so the kernel can copy complete interior pages
//! without first filling or eagerly touching a second file-sized buffer.
use crate::{Result, Snapshot};
use std::mem::MaybeUninit;
use std::sync::Arc;

#[cfg(target_os = "macos")]
fn interior(src: &[u8], dst: &mut [MaybeUninit<u8>]) -> Option<std::ops::Range<usize>> {
    unsafe extern "C" {
        static mach_task_self_: libc::mach_port_t;
        fn mach_vm_copy(task: libc::mach_port_t, src: u64, size: u64, dst: u64) -> libc::c_int;
    }
    if src.len() < 16 << 20 || src.len() != dst.len() {
        return None;
    }
    // SAFETY: sysconf has no pointer arguments.
    let page = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).ok()?;
    if !page.is_power_of_two() {
        return None;
    }
    let head = src.as_ptr().align_offset(page);
    if head != dst.as_ptr().align_offset(page) || head >= src.len() {
        return None;
    }
    let size = (src.len() - head) / page * page;
    if size == 0 {
        return None;
    }
    // SAFETY: both disjoint buffers remain live in this task. All addresses
    // and lengths are aligned and strictly contained in the slices. The Arc
    // headers, neighbouring bytes and the new suffix are never mapped over.
    let result = unsafe {
        mach_vm_copy(
            mach_task_self_,
            src[head..].as_ptr() as u64,
            size as u64,
            dst[head..].as_mut_ptr() as u64,
        )
    };
    (result == 0).then_some(head..head + size)
}

pub(crate) fn extend(bytes: &[u8], suffix: &[u8]) -> Result<Snapshot> {
    let len = bytes
        .len()
        .checked_add(suffix.len())
        .filter(|n| *n <= crate::worker::MAX_INPUT)
        .ok_or("PDF non valido.")?;
    let mut next = Arc::<[u8]>::new_uninit_slice(len);
    let (prefix, tail) = Arc::get_mut(&mut next)
        .ok_or("PDF non valido.")?
        .split_at_mut(bytes.len());
    #[cfg(target_os = "macos")]
    let copied = interior(bytes, prefix).unwrap_or(0..0);
    #[cfg(not(target_os = "macos"))]
    let copied = 0..0;
    prefix[..copied.start].write_copy_of_slice(&bytes[..copied.start]);
    prefix[copied.end..].write_copy_of_slice(&bytes[copied.end..]);
    tail.write_copy_of_slice(suffix);
    // SAFETY: the successful kernel copy (if any), both edge copies and the
    // suffix cover the entire allocation. On any failure we copy all bytes.
    Ok(unsafe { next.assume_init() })
}

#[test]
fn append_keeps_unaligned_edges_and_independent_snapshots() -> Result<()> {
    for size in [0, 1, 4095, 16384, (16 << 20) + 73] {
        let mut original: Snapshot = (0..size).map(|i| (i % 251) as u8).collect();
        let mut next = extend(&original, b"tail")?;
        assert_eq!(&next[..size], &*original);
        assert_eq!(&next[size..], b"tail");
        if size > 0 {
            let at = size / 2;
            Arc::get_mut(&mut original).unwrap()[at] ^= 17;
            assert_eq!(next[at], (at % 251) as u8);
            Arc::get_mut(&mut next).unwrap()[at] ^= 42;
            assert_eq!(original[at], (at % 251) as u8 ^ 17);
        }
    }
    Ok(())
}
