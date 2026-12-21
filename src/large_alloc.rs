//! The system allocator can keep several gigabytes of empty large allocations
//! resident after repeated edits. Give large Rust buffers their own anonymous
//! mappings, whose lifetime ends with their last owner. Native libraries and
//! ordinary allocations keep their system allocator.
use std::alloc::{GlobalAlloc, Layout, System};
use std::ptr;

const LARGE: usize = 16 << 20;
struct Buffers;

#[global_allocator]
static ALLOCATOR: Buffers = Buffers;

fn mapped(layout: Layout) -> bool {
    // Mappings on both supported Mac architectures are at least 4 KiB aligned.
    layout.size() >= LARGE && layout.align() <= 4096
}

// SAFETY: allocator choice is entirely determined by the allocation's Layout.
// Anonymous mappings are private, zero-filled, non-executable and page-aligned.
// We pass the *original* pointer and length back to the matching allocator.
// All entry points are thread-safe and perform no recursive Rust allocations.
unsafe impl GlobalAlloc for Buffers {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !mapped(layout) {
            return unsafe { System.alloc(layout) };
        }
        let p = unsafe {
            libc::mmap(
                ptr::null_mut(),
                layout.size(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        if p == libc::MAP_FAILED {
            ptr::null_mut()
        } else {
            p.cast()
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if mapped(layout) {
            unsafe { self.alloc(layout) }
        } else {
            unsafe { System.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        if mapped(layout) {
            unsafe {
                libc::munmap(p.cast(), layout.size());
            }
        } else {
            unsafe {
                System.dealloc(p, layout);
            }
        }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // GlobalAlloc requires a valid new size at the original alignment.
        let next = unsafe { Layout::from_size_align_unchecked(size, layout.align()) };
        if !mapped(layout) && !mapped(next) {
            return unsafe { System.realloc(p, layout, size) };
        }
        let out = unsafe { self.alloc(next) };
        if !out.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(p, out, layout.size().min(size));
                self.dealloc(p, layout);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_buffers_cross_the_boundary_in_both_directions() {
        let mut v = vec![42u8; 1024];
        v.resize(LARGE + 37, 73);
        assert!(v[..1024].iter().all(|n| *n == 42));
        v.resize(2 * LARGE + 39, 19);
        assert_eq!(&v[LARGE + 36..LARGE + 38], &[73, 19]);
        v.truncate(2048);
        v.shrink_to_fit();
        assert_eq!(&v[1023..1025], &[42, 73]);
        let zero = vec![0u8; LARGE + 11];
        assert!(zero.iter().all(|n| *n == 0));
        assert!(!mapped(Layout::from_size_align(LARGE, 8192).unwrap()));
    }
}
