//! Audited caller-owned static storage slot for C11 FFI handles.
//!
//! All five opaque C handle types (`DnDeviceStorage`, `DnHostStorage`, `DnGroup2Storage`,
//! `DnUcmmStorage`, and `DnScannerStorage`) share the same lifecycle and reentrancy state machine:
//!
//! - `0` (`UNINITIALIZED`): zero-initialized caller buffer or freshly deinitialized slot.
//! - `LIVE_TAG`: live instance owned at a fixed address; distinct per handle type so
//!   cross-handle casts fail deterministically with [`DN_STATE`].
//! - `LIVE_TAG | IN_CALL_BIT`: active call or lifecycle transition; reentrant calls into the same
//!   handle fail deterministically with [`DN_BUSY`] without creating overlapping `&mut` borrows.
//! - `POISONED_TAG`: slot unwound during a Rust panic inside an active call; all subsequent calls
//!   fail deterministically with [`DN_STATE`] until zero-reinitialized by the caller.
//!
//! The `state` tag lives inside [`UnsafeCell`] and is always accessed through raw-pointer field
//! projections (`&raw const (*slot).state` / `&raw mut (*slot).value`), never as part of a
//! whole-struct `&mut FfiSlot` borrow, so Stacked/Tree Borrows aliasing invariants remain intact
//! even when a synchronous C callback attempts a reentrant FFI call.

use crate::{DN_BUSY, DN_INVALID, DN_OK, DN_STATE, DnStatus, valid};
use core::{
    cell::UnsafeCell,
    mem::{self, MaybeUninit},
};

const UNINITIALIZED: u32 = 0;
const IN_CALL_BIT: u32 = 1 << 31;
const POISONED_TAG: u32 = 0x504F_4953; // "POIS", distinct from UNINITIALIZED, LIVE_TAG, and IN_CALL

struct CallGuard {
    state: *mut u32,
    next_state: u32,
}

impl CallGuard {
    const fn new(state: *mut u32) -> Self {
        Self {
            state,
            next_state: POISONED_TAG,
        }
    }

    fn finish(mut self, next_state: u32) {
        self.next_state = next_state;
    }
}

impl Drop for CallGuard {
    fn drop(&mut self) {
        // When `finish()` was not reached (panic unwind), `next_state` remains `POISONED_TAG`
        // so partially mutated state cannot be accessed again.
        // SAFETY: `self.state` points to the `UnsafeCell<u32>` tag of a pinned, caller-owned
        // `FfiSlot`, disjoint from any `&mut` borrow of `value` which has already ended.
        unsafe {
            self.state.write(self.next_state);
        }
    }
}

/// Pinned, caller-owned FFI slot holding a lifecycle tag and an inline payload `T`.
#[repr(C)]
pub(crate) struct FfiSlot<T, const LIVE_TAG: u32> {
    // Kept behind `UnsafeCell` and never included in `&mut` borrows so reentrant C callbacks
    // can soundly read `state` and observe `IN_CALL` without Stacked/Tree Borrows aliasing UB.
    state: UnsafeCell<u32>,
    value: MaybeUninit<T>,
}

impl<T, const LIVE_TAG: u32> FfiSlot<T, LIVE_TAG> {
    const IN_CALL: u32 = LIVE_TAG | IN_CALL_BIT;

    /// Asserts at compile time that `Self` fits inside opaque storage `S` and has no drop glue.
    pub(crate) const fn assert_fits<S>() {
        assert!(
            LIVE_TAG != UNINITIALIZED && LIVE_TAG != POISONED_TAG && (LIVE_TAG & IN_CALL_BIT) == 0,
            "FfiSlot LIVE_TAG must be non-zero, distinct from POISONED_TAG, with the high bit clear"
        );
        assert!(
            mem::size_of::<Self>() <= mem::size_of::<S>(),
            "FfiSlot exceeds opaque C storage buffer size"
        );
        assert!(
            mem::align_of::<Self>() <= mem::align_of::<S>(),
            "FfiSlot alignment exceeds opaque C storage buffer alignment"
        );
        assert!(
            !mem::needs_drop::<T>(),
            "FfiSlot payload must have no drop glue"
        );
    }

    /// Initializes `storage` in place using `init` while holding the `IN_CALL` transition guard.
    ///
    /// Returns [`DN_OK`] on success, [`DN_INVALID`] if `storage` is null/misaligned or
    /// `storage_bytes < size_of::<S>()`, [`DN_BUSY`] on reentrant invocation, [`DN_STATE`] if
    /// `storage` is already initialized, or the error status returned by `init` (restoring the
    /// slot tag to `UNINITIALIZED`).
    ///
    /// # Safety
    ///
    /// - If non-null and aligned, `storage` must point to caller-owned storage `S` of at least
    ///   `storage_bytes` bytes that was zero-initialized before first use (or previously released
    ///   by [`Self::deinit`]) and is accessed serially.
    /// - `init` must fully initialize its `&mut MaybeUninit<T>` argument whenever it returns
    ///   `Ok(())`, and leave no un-dropped state behind when it returns `Err(_)`.
    pub(crate) unsafe fn try_init_in_place<S>(
        storage: *mut S,
        storage_bytes: usize,
        init: impl FnOnce(&mut MaybeUninit<T>) -> Result<(), DnStatus>,
    ) -> DnStatus {
        const { Self::assert_fits::<S>() };
        if !valid(storage) || storage_bytes < mem::size_of::<S>() {
            return DN_INVALID;
        }
        let slot = storage.cast::<Self>();
        // SAFETY: `storage` is non-null, aligned, and at least `size_of::<S>() >= size_of::<Self>()`
        // bytes; `&raw const (*slot).state` projects the field without creating any reference.
        let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
        // SAFETY: Caller zero-initialized `storage` before first use (or this module maintains it),
        // and `state` is never covered by a `&mut` reference.
        match unsafe { tag.read() } {
            UNINITIALIZED => {}
            state if state == Self::IN_CALL => return DN_BUSY,
            _ => return DN_STATE,
        }
        // SAFETY: Serialized access guarantees exclusive write access to `state` here.
        unsafe {
            tag.write(Self::IN_CALL);
        }
        let guard = CallGuard::new(tag);
        // SAFETY: `value` is disjoint from `state` inside caller-owned, aligned `storage`, and
        // `state` was `UNINITIALIZED`. The borrow ends before `guard` finishes or drops.
        let value_slot = unsafe { &mut (*slot).value };
        match init(value_slot) {
            Ok(()) => {
                guard.finish(LIVE_TAG);
                DN_OK
            }
            Err(status) => {
                guard.finish(UNINITIALIZED);
                status
            }
        }
    }

    /// Initializes `storage` in place with an infallible `MaybeUninit` initializer.
    ///
    /// # Safety
    ///
    /// Same storage preconditions as [`Self::try_init_in_place`].
    #[cfg(feature = "host")]
    pub(crate) unsafe fn init_in_place<S>(
        storage: *mut S,
        storage_bytes: usize,
        init: impl FnOnce(&mut MaybeUninit<T>) -> &mut T,
    ) -> DnStatus {
        // SAFETY: Returning `&mut T` proves `init` initialized `slot` before returning `Ok(())`.
        unsafe {
            Self::try_init_in_place(storage, storage_bytes, |slot| {
                let _initialized = init(slot);
                Ok(())
            })
        }
    }

    /// Initializes `storage` with a fallible value constructor.
    ///
    /// # Safety
    ///
    /// Same storage preconditions as [`Self::try_init_in_place`].
    #[cfg(feature = "host")]
    pub(crate) unsafe fn try_init<S>(
        storage: *mut S,
        storage_bytes: usize,
        init: impl FnOnce() -> Result<T, DnStatus>,
    ) -> DnStatus {
        // SAFETY: On `Ok(val)`, `slot.write(val)` fully initializes `slot`.
        unsafe {
            Self::try_init_in_place(storage, storage_bytes, |slot| {
                slot.write(init()?);
                Ok(())
            })
        }
    }

    /// Enters a live slot exclusively, rejecting reentrant calls with [`DN_BUSY`].
    ///
    /// # Safety
    ///
    /// If non-null and aligned, `storage` must point to caller-owned storage `S` that was
    /// zero-initialized before first use, stays at a fixed address while live, and is accessed
    /// serially.
    pub(crate) unsafe fn with<S>(
        storage: *mut S,
        operation: impl FnOnce(&mut T) -> DnStatus,
    ) -> DnStatus {
        const { Self::assert_fits::<S>() };
        if !valid(storage) {
            return DN_INVALID;
        }
        let slot = storage.cast::<Self>();
        // SAFETY: `storage` is non-null, aligned, and valid for `Self`; projecting
        // `&raw const (*slot).state` forms no reference.
        let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
        // SAFETY: The storage contract guarantees `state` is initialized (zeroed or set by this
        // module) and never covered by any `&mut` reference during an active call.
        match unsafe { tag.read() } {
            state if state == LIVE_TAG => {}
            state if state == Self::IN_CALL => return DN_BUSY,
            _ => return DN_STATE,
        }
        // SAFETY: Serialized access guarantees exclusive write access to `state` here.
        unsafe {
            tag.write(Self::IN_CALL);
        }
        let guard = CallGuard::new(tag);
        // SAFETY: `state` was `LIVE_TAG`, so `value` was initialized by `try_init_in_place` and
        // not yet deinitialized. Projecting `(&raw mut (*slot).value).cast::<T>()` leaves `state`
        // completely unborrowed so any reentrant callback can soundly read `state` and see
        // `IN_CALL`. The borrow ends before `guard.finish` restores `LIVE_TAG`.
        let value_ptr = unsafe { &raw mut (*slot).value }.cast::<T>();
        // SAFETY: `value_ptr` points to the initialized, aligned, exclusively accessed `T`.
        let status = operation(unsafe { &mut *value_ptr });
        guard.finish(LIVE_TAG);
        status
    }

    /// Deinitializes a live slot and resets its lifecycle tag to `UNINITIALIZED`.
    ///
    /// # Safety
    ///
    /// If non-null and aligned, `storage` must point to caller-owned storage `S` whose lifecycle
    /// tag is initialized (zeroed before first use or managed by this module) and accessed
    /// serially.
    pub(crate) unsafe fn deinit<S>(storage: *mut S) -> DnStatus {
        const { Self::assert_fits::<S>() };
        if !valid(storage) {
            return DN_INVALID;
        }
        let slot = storage.cast::<Self>();
        // SAFETY: `storage` is non-null, aligned, and valid for `Self`.
        let tag = UnsafeCell::raw_get(unsafe { &raw const (*slot).state });
        // SAFETY: `state` is initialized and never borrowed by `&mut`.
        match unsafe { tag.read() } {
            state if state == LIVE_TAG => {}
            state if state == Self::IN_CALL => return DN_BUSY,
            _ => return DN_STATE,
        }
        // SAFETY: Serialized access guarantees exclusive write access to `state` here.
        unsafe {
            tag.write(Self::IN_CALL);
        }
        let guard = CallGuard::new(tag);
        // SAFETY: `slot` is valid for `Self`; raw projection keeps `state` unborrowed.
        let value_ptr = unsafe { &raw mut (*slot).value }.cast::<T>();
        // SAFETY: `state` was `LIVE_TAG`, so `value_ptr` points to an initialized `T`.
        unsafe {
            value_ptr.drop_in_place();
        }
        guard.finish(UNINITIALIZED);
        DN_OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;

    #[repr(C, align(8))]
    struct TestStorage {
        words: [u64; 8],
    }

    const TAG_A: u32 = 0x444e_0010;
    const TAG_B: u32 = 0x444e_0020;

    type SlotA = FfiSlot<u64, TAG_A>;
    type SlotB = FfiSlot<u64, TAG_B>;

    #[test]
    fn lifecycle_init_deinit_and_cross_tag_isolation() {
        let mut storage = TestStorage { words: [0; 8] };
        let storage_ptr = &raw mut storage;

        // SAFETY: Null storage pointer is tested for `DN_INVALID`.
        let rc_null = unsafe {
            SlotA::try_init_in_place::<TestStorage>(ptr::null_mut(), 64, |s| {
                s.write(1);
                Ok(())
            })
        };
        assert_eq!(rc_null, DN_INVALID, "null storage must return DN_INVALID");

        // SAFETY: Undersized byte count is tested for `DN_INVALID`.
        let rc_small = unsafe {
            SlotA::try_init_in_place(storage_ptr, 63, |s| {
                s.write(1);
                Ok(())
            })
        };
        assert_eq!(
            rc_small, DN_INVALID,
            "undersized storage must return DN_INVALID"
        );

        // SAFETY: `storage` is zero-initialized and stack-owned.
        let rc_uninit = unsafe { SlotA::with(storage_ptr, |_| DN_OK) };
        assert_eq!(
            rc_uninit, DN_STATE,
            "uninitialized slot must return DN_STATE"
        );

        // SAFETY: `storage` is zero-initialized and stack-owned.
        let rc_deinit_uninit = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(
            rc_deinit_uninit, DN_STATE,
            "deinit on uninitialized slot must return DN_STATE"
        );

        // SAFETY: `storage` is zero-initialized and stack-owned.
        let rc_fail = unsafe { SlotA::try_init_in_place(storage_ptr, 64, |_| Err(DN_INVALID)) };
        assert_eq!(rc_fail, DN_INVALID, "failed init must propagate status");

        // SAFETY: Failed init left `storage` cleanly uninitialized.
        let rc_init = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(42);
                Ok(())
            })
        };
        assert_eq!(rc_init, DN_OK, "retry after failed init must succeed");

        // SAFETY: `storage` is live.
        let rc_double = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(99);
                Ok(())
            })
        };
        assert_eq!(rc_double, DN_STATE, "double init must return DN_STATE");

        // SAFETY: Testing cross-tag isolation on live `SlotA`.
        let rc_cross_with = unsafe { SlotB::with(storage_ptr, |_| DN_OK) };
        assert_eq!(
            rc_cross_with, DN_STATE,
            "cross-tag with must return DN_STATE"
        );

        // SAFETY: Testing cross-tag isolation on live `SlotA`.
        let rc_cross_deinit = unsafe { SlotB::deinit(storage_ptr) };
        assert_eq!(
            rc_cross_deinit, DN_STATE,
            "cross-tag deinit must return DN_STATE"
        );

        // SAFETY: `storage` holds a live `SlotA`.
        let rc_deinit = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(rc_deinit, DN_OK, "deinit must succeed");

        // SAFETY: `storage` was deinitialized.
        let rc_deinit2 = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(rc_deinit2, DN_STATE, "double deinit must return DN_STATE");

        // SAFETY: Deinitialized `storage` is reusable.
        let rc_reuse = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(7);
                Ok(())
            })
        };
        assert_eq!(rc_reuse, DN_OK, "re-init after deinit must succeed");

        // SAFETY: `storage` holds a live `SlotA`.
        let rc_final = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(rc_final, DN_OK, "final deinit must succeed");
    }

    #[test]
    fn reentrant_slot_calls_return_busy_without_aliasing() {
        let mut storage = TestStorage { words: [0; 8] };
        let storage_ptr = &raw mut storage;

        // SAFETY: `storage` is zero-initialized and stack-owned.
        let rc_init = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(42);
                Ok(())
            })
        };
        assert_eq!(rc_init, DN_OK, "init must succeed");

        let mut inner_with_rc = 0;
        let mut inner_deinit_rc = 0;
        let mut inner_init_rc = 0;
        let mut inner_cross_rc = 0;
        let outer = |val: &mut u64| {
            assert_eq!(*val, 42, "initial payload mismatch");
            *val = 100;
            // SAFETY: Reentrant `SlotA::with` observes `IN_CALL` and returns `DN_BUSY`.
            inner_with_rc = unsafe { SlotA::with(storage_ptr, |_| DN_OK) };
            // SAFETY: Reentrant `SlotA::deinit` observes `IN_CALL` and returns `DN_BUSY`.
            inner_deinit_rc = unsafe { SlotA::deinit(storage_ptr) };
            // SAFETY: Reentrant `SlotA::try_init_in_place` observes `IN_CALL` and returns `DN_BUSY`.
            inner_init_rc = unsafe {
                SlotA::try_init_in_place(storage_ptr, 64, |s| {
                    s.write(0);
                    Ok(())
                })
            };
            // SAFETY: Cross-tag `SlotB::with` observes mismatched tag and returns `DN_STATE`.
            inner_cross_rc = unsafe { SlotB::with(storage_ptr, |_| DN_OK) };
            DN_OK
        };
        // SAFETY: `storage` holds a live `SlotA`.
        let rc_outer = unsafe { SlotA::with(storage_ptr, outer) };
        assert_eq!(rc_outer, DN_OK, "outer call must succeed");
        assert_eq!(inner_with_rc, DN_BUSY, "reentrant with must return DN_BUSY");
        assert_eq!(
            inner_deinit_rc, DN_BUSY,
            "reentrant deinit must return DN_BUSY"
        );
        assert_eq!(inner_init_rc, DN_BUSY, "reentrant init must return DN_BUSY");
        assert_eq!(
            inner_cross_rc, DN_STATE,
            "reentrant cross-tag must return DN_STATE"
        );

        // SAFETY: `storage` holds a live `SlotA`.
        let rc_check = unsafe {
            SlotA::with(storage_ptr, |val| {
                assert_eq!(*val, 100, "updated payload must persist");
                DN_OK
            })
        };
        assert_eq!(rc_check, DN_OK, "post-reentrancy call must succeed");

        // SAFETY: `storage` holds a live `SlotA`.
        let rc_deinit = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(rc_deinit, DN_OK, "deinit must succeed");
    }

    #[test]
    fn panic_unwind_inside_slot_poisons_slot_as_dn_state() {
        extern crate std;

        let mut storage = TestStorage { words: [0; 8] };
        let storage_ptr = &raw mut storage;

        // Panic during `try_init_in_place` must poison the slot rather than leave it live or uninit.
        let init_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `storage` is zero-initialized and stack-owned.
            let _ = unsafe {
                SlotA::try_init_in_place(storage_ptr, 64, |_| {
                    panic!("simulated init panic");
                })
            };
        }));
        assert!(init_panicked.is_err(), "init panic must unwind");
        // SAFETY: `storage` tag was poisoned by the unwind above.
        let rc_poisoned_with = unsafe { SlotA::with(storage_ptr, |_| DN_OK) };
        assert_eq!(
            rc_poisoned_with, DN_STATE,
            "poisoned init slot must reject with()"
        );
        // SAFETY: `storage` tag was poisoned by the unwind above.
        let rc_poisoned_deinit = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(
            rc_poisoned_deinit, DN_STATE,
            "poisoned init slot must reject deinit()"
        );
        // SAFETY: `storage` tag was poisoned by the unwind above.
        let rc_init_retry = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(1);
                Ok(())
            })
        };
        assert_eq!(
            rc_init_retry, DN_STATE,
            "poisoned init slot must reject re-init until caller zeroes storage"
        );

        // Fresh storage: panic during `SlotA::with` must poison instead of restoring `LIVE_TAG`.
        storage = TestStorage { words: [0; 8] };
        let storage_ptr = &raw mut storage;
        // SAFETY: `storage` is freshly zero-initialized.
        let rc_init = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(77);
                Ok(())
            })
        };
        assert_eq!(rc_init, DN_OK, "init must succeed");

        let with_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // SAFETY: `storage` holds a live `SlotA`.
            let _ = unsafe {
                SlotA::with(storage_ptr, |val| {
                    *val = 999;
                    panic!("simulated callback panic");
                })
            };
        }));
        assert!(with_panicked.is_err(), "with panic must unwind");

        // SAFETY: `storage` tag was poisoned during unwind.
        let rc_with_after = unsafe { SlotA::with(storage_ptr, |_| DN_OK) };
        assert_eq!(
            rc_with_after, DN_STATE,
            "poisoned slot after with() panic must not restore LIVE_TAG"
        );
        // SAFETY: `storage` tag was poisoned during unwind.
        let rc_deinit_after = unsafe { SlotA::deinit(storage_ptr) };
        assert_eq!(
            rc_deinit_after, DN_STATE,
            "poisoned slot after with() panic must reject deinit()"
        );
        // SAFETY: `storage` tag was poisoned during unwind.
        let rc_retry_after = unsafe {
            SlotA::try_init_in_place(storage_ptr, 64, |s| {
                s.write(1);
                Ok(())
            })
        };
        assert_eq!(
            rc_retry_after, DN_STATE,
            "poisoned slot after with() panic must reject re-init"
        );
    }
}
