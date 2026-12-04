#![cfg(feature = "device")]

use core::{mem::MaybeUninit, ptr};
use devicenet_ffi::{
    DN_INVALID, DN_OK, DN_STATE, DnDeviceConfig, DnDeviceStorage, DnSwitchConfig, dn_device_deinit,
    dn_device_init, dn_device_predefined_capability,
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
            &config,
            0,
        )
    };
    assert_eq!(status, DN_OK);
}

fn capability(storage: &mut MaybeUninit<DnDeviceStorage>, choice: u8) -> u8 {
    let mut value = 0xff;
    // SAFETY: `storage` is live and disjoint from stack-owned `value`.
    let status =
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), choice, &mut value) };
    assert_eq!(status, DN_OK);
    value
}

#[test]
fn generic_device_reports_compiled_choices_and_its_missing_poll_bindings() {
    // Choice bits follow Vol. 3 Ed. 1.16 §3-5.1.1, table 3-5.2.
    let mut storage = MaybeUninit::zeroed();
    init(&mut storage, 0);

    let explicit = if cfg!(any(feature = "group2-only", feature = "ucmm")) {
        3
    } else {
        0
    };
    let poll = if cfg!(feature = "poll") { 2 } else { 0 };
    assert_eq!(capability(&mut storage, 1), explicit);
    assert_eq!(capability(&mut storage, 2), poll);
    for (choice, selected) in [
        (4, cfg!(feature = "bit-strobe")),
        (8, cfg!(feature = "multicast-poll")),
        (16, cfg!(feature = "cos")),
        (32, cfg!(feature = "cyclic")),
    ] {
        assert_eq!(
            capability(&mut storage, choice),
            if selected { 2 } else { 0 }
        );
    }
    // SAFETY: `storage` holds a live device initialized by `init`.
    assert_eq!(unsafe { dn_device_deinit(storage.as_mut_ptr()) }, DN_OK);
}

#[cfg(all(feature = "ucmm", feature = "group2-only"))]
#[test]
fn predefined_explicit_is_natively_allocatable_on_ucmm_mode() {
    let mut storage = MaybeUninit::zeroed();
    init(&mut storage, 2);
    assert_eq!(capability(&mut storage, 1), 3);
    // SAFETY: `storage` holds a live device initialized by `init`.
    assert_eq!(unsafe { dn_device_deinit(storage.as_mut_ptr()) }, DN_OK);
}

#[test]
fn query_rejects_invalid_choices_and_inactive_storage() {
    let mut storage = MaybeUninit::zeroed();
    let mut out = 0xff;
    assert_eq!(
        // SAFETY: `storage` is zero-initialized and disjoint from `out`.
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, &mut out) },
        DN_STATE
    );
    init(&mut storage, 0);
    for choice in [0, 3, 0x40, 0x80] {
        assert_eq!(
            // SAFETY: `storage` is live and disjoint from `out`.
            unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), choice, &mut out) },
            DN_INVALID
        );
    }
    assert_eq!(
        // SAFETY: `storage` is live; null `out` is tested for `DN_INVALID`.
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, ptr::null_mut()) },
        DN_INVALID
    );
    // SAFETY: `storage` holds a live device.
    assert_eq!(unsafe { dn_device_deinit(storage.as_mut_ptr()) }, DN_OK);
    assert_eq!(
        // SAFETY: `storage` was deinitialized and is disjoint from `out`.
        unsafe { dn_device_predefined_capability(storage.as_mut_ptr(), 1, &mut out) },
        DN_STATE
    );
    assert_eq!(out, 0xff);
}
