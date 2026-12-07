//! Integration tests for `dn_device_predefined_capability` across Cargo feature sets.

#![cfg(feature = "device")]

use core::{mem::MaybeUninit, ptr};
use devicenet_ffi::protocol_enums::cip::DeviceNetAllocFlag;
use devicenet_ffi::{
    DN_CAP_ALLOCATABLE, DN_CAP_DISABLED, DN_CAP_UNAVAILABLE, DN_INVALID, DN_MODE_DEFAULT, DN_OK,
    DN_STATE, DnDeviceConfig, DnDeviceStorage, DnPredefinedCapability, DnSwitchConfig,
    dn_device_deinit, dn_device_init, dn_device_predefined_capability,
};

fn init(storage: &mut MaybeUninit<DnDeviceStorage>, mode: u8) {
    let config = DnDeviceConfig {
        serial_number: 1,
        vendor_id: 2,
        product_code: 3,
        cos_sample_period_ms: 0,
        major_revision: 1,
        minor_revision: 0,
        mac_id: 4,
        baud_rate: 0,
        mode,
        switches: DnSwitchConfig::default(),
    };
    // SAFETY: `storage` is zero-initialized, aligned, and valid for `size_of::<DnDeviceStorage>()`.
    let status = unsafe {
        dn_device_init(
            storage.as_mut_ptr(),
            size_of::<DnDeviceStorage>(),
            &raw const config,
            0,
            ptr::null(),
        )
    };
    assert_eq!(status, DN_OK, "dn_device_init must succeed");
}

fn capability(storage: &mut MaybeUninit<DnDeviceStorage>, choice: u8) -> DnPredefinedCapability {
    let mut value = 0xff;
    // SAFETY: `storage` is live and disjoint from stack-owned `value`.
    let status =
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), choice, &raw mut value) };
    assert_eq!(
        status, DN_OK,
        "dn_device_predefined_capability must succeed for valid choice 0x{choice:02x}"
    );
    value
}

#[test]
fn generic_device_reports_compiled_choices_and_its_missing_poll_bindings() {
    // Choice bits follow Vol. 3 Ed. 1.16 §3-5.1.1, table 3-5.2.
    let mut storage = MaybeUninit::zeroed();
    init(&mut storage, DN_MODE_DEFAULT);

    let explicit = if cfg!(any(feature = "group2-only", feature = "ucmm")) {
        DN_CAP_ALLOCATABLE
    } else {
        DN_CAP_DISABLED
    };
    let poll = if cfg!(feature = "poll") {
        DN_CAP_UNAVAILABLE
    } else {
        DN_CAP_DISABLED
    };
    assert_eq!(
        capability(&mut storage, DeviceNetAllocFlag::Explicit as u8),
        explicit,
        "predefined explicit capability mismatch"
    );
    assert_eq!(
        capability(&mut storage, DeviceNetAllocFlag::Poll as u8),
        poll,
        "generic device Poll capability must be Unavailable when poll feature enabled"
    );
    for (choice, selected) in [
        (
            DeviceNetAllocFlag::BitStrobe as u8,
            cfg!(feature = "bit-strobe"),
        ),
        (
            DeviceNetAllocFlag::MulticastPoll as u8,
            cfg!(feature = "multicast-poll"),
        ),
        (DeviceNetAllocFlag::Cos as u8, cfg!(feature = "cos")),
        (DeviceNetAllocFlag::Cyclic as u8, cfg!(feature = "cyclic")),
    ] {
        assert_eq!(
            capability(&mut storage, choice),
            if selected {
                DN_CAP_UNAVAILABLE
            } else {
                DN_CAP_DISABLED
            },
            "choice 0x{choice:02x} capability mismatch"
        );
    }
    // SAFETY: `storage` holds a live device initialized by `init`.
    let rc_deinit = unsafe { dn_device_deinit(storage.as_mut_ptr()) };
    assert_eq!(rc_deinit, DN_OK, "deinit must succeed");
}

#[cfg(all(feature = "ucmm", feature = "group2-only"))]
#[test]
fn predefined_explicit_is_natively_allocatable_on_ucmm_mode() {
    let mut storage = MaybeUninit::zeroed();
    init(&mut storage, devicenet_ffi::DN_MODE_UCMM);
    assert_eq!(
        capability(&mut storage, DeviceNetAllocFlag::Explicit as u8),
        DN_CAP_ALLOCATABLE,
        "UCMM device still allows predefined Explicit allocation"
    );
    // SAFETY: `storage` holds a live device initialized by `init`.
    let rc_deinit = unsafe { dn_device_deinit(storage.as_mut_ptr()) };
    assert_eq!(rc_deinit, DN_OK, "deinit must succeed");
}

#[test]
fn query_rejects_invalid_choices_and_inactive_storage() {
    let mut storage = MaybeUninit::zeroed();
    let mut out = 0xff;
    // SAFETY: `storage` is zero-initialized and disjoint from `out`.
    let rc_inactive =
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, &raw mut out) };
    assert_eq!(
        rc_inactive, DN_STATE,
        "inactive storage must return DN_STATE"
    );
    init(&mut storage, DN_MODE_DEFAULT);
    for choice in [0, 3, 0x40, 0x80] {
        // SAFETY: `storage` is live and disjoint from `out`.
        let rc_bad =
            unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), choice, &raw mut out) };
        assert_eq!(
            rc_bad, DN_INVALID,
            "choice 0x{choice:02x} must return DN_INVALID"
        );
    }
    // SAFETY: `storage` is live; null `out` is tested for `DN_INVALID`.
    let rc_null =
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, ptr::null_mut()) };
    assert_eq!(rc_null, DN_INVALID, "null out must return DN_INVALID");
    // SAFETY: `storage` holds a live device.
    let rc_deinit = unsafe { dn_device_deinit(storage.as_mut_ptr()) };
    assert_eq!(rc_deinit, DN_OK, "deinit must succeed");
    // SAFETY: `storage` was deinitialized and is disjoint from `out`.
    let rc_after =
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, &raw mut out) };
    assert_eq!(
        rc_after, DN_STATE,
        "deinitialized storage must return DN_STATE"
    );
    assert_eq!(
        out, 0xff,
        "failed capability queries must never overwrite out"
    );
}
