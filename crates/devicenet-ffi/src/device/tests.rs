use super::*;
#[cfg(any(feature = "mfc", feature = "custom-objects"))]
use crate::DnCipStatus;
#[cfg(all(feature = "poll", any(feature = "mfc", feature = "custom-objects")))]
use crate::protocol_enums::cip::DeviceNetAllocFlag;
use crate::protocol_enums::cip::{CipGeneralStatusAbi, IdentityResetType};
use core::ffi::c_void;
use devicenet_core::ObjectPath;
#[cfg(all(feature = "emfc", feature = "custom-objects"))]
use devicenet_core::protocol::{attr, class_id, service};

const fn zero_storage() -> DnDeviceStorage {
    DnDeviceStorage {
        words: [0; DN_DEVICE_STORAGE_BYTES / 8],
    }
}

fn base_config(mac_id: u8, baud_rate: u8) -> DnDeviceConfig {
    DnDeviceConfig {
        serial_number: 0x1010_2020,
        vendor_id: 0x1234,
        product_code: 0x0027,
        cos_sample_period_ms: 0,
        major_revision: 1,
        minor_revision: 1,
        mac_id,
        baud_rate,
        mode: DN_MODE_DEFAULT,
        switches: DnSwitchConfig::default(),
    }
}

const fn attr_req(service: u8, class_id: u16, instance_id: u16, attribute_id: u16) -> DnRequest {
    DnRequest {
        class_id,
        instance_id,
        attribute_id,
        service,
        has_attribute: 1,
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
const fn svc_req(service: u8, class_id: u16, instance_id: u16) -> DnRequest {
    DnRequest {
        class_id,
        instance_id,
        attribute_id: 0,
        service,
        has_attribute: 0,
    }
}

/// Dispatches a local request against a stack-owned live device storage.
///
/// # Safety
/// `storage` must point to a live, fixed-address `DnDeviceStorage`.
unsafe fn dispatch_raw(
    storage: *mut DnDeviceStorage,
    req: DnRequest,
    input: &[u8],
    out: &mut [u8],
) -> (DnStatus, usize) {
    let mut written = 0usize;
    let in_ptr = if input.is_empty() {
        ptr::null()
    } else {
        input.as_ptr()
    };
    let out_ptr = if out.is_empty() {
        ptr::null_mut()
    } else {
        out.as_mut_ptr()
    };
    // SAFETY: Caller guarantees `storage` is live and disjoint from stack-owned slices/locals.
    let rc = unsafe {
        dn_device_dispatch(
            storage,
            &raw const req,
            in_ptr,
            input.len(),
            out_ptr,
            out.len(),
            &raw mut written,
        )
    };
    (rc, written)
}

#[derive(Default)]
struct NvAndProdCtx {
    boi: Option<u8>,
    mac: Option<u8>,
    baud: Option<u8>,
    clears: u32,
    last_reset: Option<u8>,
    resets: u32,
}

unsafe extern "C" fn nv_load(
    ctx: *mut c_void,
    key: DnNvKey,
    dest: *mut u8,
    cap: usize,
    written: *mut usize,
) -> DnNvStatus {
    // SAFETY: Test binds `ctx` to stack-owned `NvAndProdCtx` for the lifetime of the device.
    let nv = unsafe { &*(ctx.cast::<NvAndProdCtx>()) };
    if key.class_id == 3 && key.instance_id == 1 && cap >= 1 {
        let slot = match key.attribute_id {
            1 => nv.mac,
            2 => nv.baud,
            3 => nv.boi,
            _ => return DN_NV_ERROR,
        };
        if let Some(v) = slot {
            // SAFETY: `cap >= 1` guarantees `dest` is valid for 1 writable byte.
            unsafe { dest.write(v) };
            // SAFETY: `written` is a valid writable `usize` pointer supplied by `CStorage`.
            unsafe { written.write(1) };
            return DN_NV_OK;
        }
        return DN_NV_NOT_FOUND;
    }
    DN_NV_ERROR
}

unsafe extern "C" fn nv_save(
    ctx: *mut c_void,
    key: DnNvKey,
    data: *const u8,
    len: usize,
) -> DnNvStatus {
    // SAFETY: Test binds `ctx` to stack-owned `NvAndProdCtx` for the lifetime of the device.
    let nv = unsafe { &mut *(ctx.cast::<NvAndProdCtx>()) };
    if key.class_id == 3 && key.instance_id == 1 && len == 1 {
        // SAFETY: `len == 1` guarantees `data` points to 1 readable byte.
        let v = unsafe { data.read() };
        match key.attribute_id {
            1 => nv.mac = Some(v),
            2 => nv.baud = Some(v),
            3 => nv.boi = Some(v),
            _ => return DN_NV_ERROR,
        }
        return DN_NV_OK;
    }
    DN_NV_ERROR
}

unsafe extern "C" fn nv_clear(ctx: *mut c_void) -> DnNvStatus {
    // SAFETY: Test binds `ctx` to stack-owned `NvAndProdCtx` for the lifetime of the device.
    let nv = unsafe { &mut *(ctx.cast::<NvAndProdCtx>()) };
    nv.boi = None;
    nv.mac = None;
    nv.baud = None;
    nv.clears += 1;
    DN_NV_OK
}

unsafe extern "C" fn prod_status(_ctx: *mut c_void) -> u16 {
    0x0104
}

unsafe extern "C" fn prod_reset(ctx: *mut c_void, kind: DnResetType) {
    // SAFETY: Test binds `ctx` to stack-owned `NvAndProdCtx` for the lifetime of the device.
    let p = unsafe { &mut *(ctx.cast::<NvAndProdCtx>()) };
    p.last_reset = Some(kind);
    p.resets += 1;
}

fn full_device_hooks(ctx: &mut NvAndProdCtx) -> DnDeviceHooks {
    DnDeviceHooks {
        ctx: (&raw mut *ctx).cast(),
        nv_load: Some(nv_load),
        nv_save: Some(nv_save),
        nv_clear_all: Some(nv_clear),
        identity_status: Some(prod_status),
        on_reset: Some(prod_reset),
    }
}

fn nv_only_hooks(ctx: &mut NvAndProdCtx) -> DnDeviceHooks {
    DnDeviceHooks {
        ctx: (&raw mut *ctx).cast(),
        nv_load: Some(nv_load),
        nv_save: Some(nv_save),
        nv_clear_all: Some(nv_clear),
        identity_status: None,
        on_reset: None,
    }
}

/// Completes Duplicate MAC admission for a live device so it enters `Online`.
///
/// # Safety
/// `storage` must point to a live, fixed-address `DnDeviceStorage`.
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
unsafe fn bring_online(storage: *mut DnDeviceStorage) {
    let mut frame = DnCanFrame::default();
    let mut token = 0u32;
    for ts in [1_000u64, 2_000] {
        // SAFETY: Caller guarantees `storage` is live and disjoint from stack locals.
        let p = unsafe { dn_device_pending_tx(storage, &raw mut frame, &raw mut token) };
        assert_eq!(p, DN_OK, "duplicate MAC probe frame must be pending");
        // SAFETY: Caller guarantees `storage` is live.
        let c = unsafe { dn_device_tx_complete(storage, token, 1) };
        assert_eq!(c, DN_OK, "duplicate MAC probe TX complete must succeed");
        // SAFETY: Caller guarantees `storage` is live.
        let t = unsafe { dn_device_on_time(storage, ts) };
        assert_eq!(t, DN_OK, "advancing duplicate MAC timer must succeed");
    }
}

#[test]
fn static_slot_sizes_fit_declared_c_storage_bounds() {
    assert!(
        mem::size_of::<DeviceSlot>() <= DN_DEVICE_STORAGE_BYTES,
        "DeviceSlot must fit in DN_DEVICE_STORAGE_BYTES"
    );
    assert!(
        mem::align_of::<DeviceSlot>() <= mem::align_of::<DnDeviceStorage>(),
        "DnDeviceStorage alignment must cover DeviceSlot"
    );
}

#[test]
fn device_lifecycle_hooks_nv_clear_and_reset_kind() {
    let mut storage = zero_storage();
    let cfg = DnDeviceConfig {
        serial_number: 0x1234_5678,
        vendor_id: 0x0042,
        product_code: 0x0099,
        major_revision: 1,
        minor_revision: 2,
        ..base_config(5, 1)
    };
    let mut ctx = NvAndProdCtx {
        boi: Some(1),
        ..NvAndProdCtx::default()
    };
    let hooks = full_device_hooks(&mut ctx);
    let name = b"Generic-DUT";
    let s = &raw mut storage;

    // SAFETY: Stack-owned `storage`, `cfg`, and `hooks` are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0x1a,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "dn_device_init with hooks must succeed");

    // Verify BOI loaded from NV via dn_device_boi.
    let mut boi = 0xffu8;
    // SAFETY: `s` is live and disjoint from `boi`.
    let rc = unsafe { dn_device_boi(s, &raw mut boi) };
    assert_eq!(rc, DN_OK, "dn_device_boi must succeed");
    assert_eq!(boi, 1, "BOI must reflect NV value loaded at init");

    // Setting product name must NOT clear previously installed hooks.
    // SAFETY: `s` is live and `name` is valid for `name.len()` bytes.
    let name_rc = unsafe { dn_device_set_product_name(s, name.as_ptr(), name.len()) };
    assert_eq!(name_rc, DN_OK, "setting product name offline must succeed");

    let mut buf = [0u8; 32];
    // SAFETY: `s` is live.
    let res = unsafe { dispatch_raw(s, attr_req(0x0e, 1, 1, 5), &[], &mut buf) };
    assert_eq!(res, (DN_OK, 2), "Identity status read must succeed");
    assert_eq!(
        u16::from_le_bytes([buf[0], buf[1]]) & 0x0104,
        0x0104,
        "identity_status hook must stay active after dn_device_set_product_name"
    );

    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 1, 1, 7), &[], &mut buf) };
    assert_eq!(rc, DN_OK, "Identity product name read must succeed");
    assert_eq!(usize::from(buf[0]), name.len(), "short string length");
    assert_eq!(
        buf.get(1..=name.len()),
        Some(name.as_slice()),
        "product name bytes must match"
    );

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    {
        // SAFETY: `s` is live.
        unsafe { bring_online(s) };
        let mut net_state = 0u8;
        // SAFETY: `s` is live and disjoint from `net_state`.
        let rc = unsafe { dn_device_network_state(s, &raw mut net_state) };
        assert_eq!(rc, DN_OK, "network state query must succeed");
        assert_eq!(net_state, DN_NET_ONLINE, "device must be online");

        // Updating product name or hooks while online must fail with DN_STATE.
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_product_name(s, name.as_ptr(), name.len()) };
        assert_eq!(rc, DN_STATE, "set_product_name must fail once online");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_hooks(s, &raw const hooks) };
        assert_eq!(rc, DN_STATE, "set_hooks must fail once online");
    }

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, IdentityResetType::RestoreKeepNet as u8) };
    assert_eq!(rc, DN_INVALID, "unsupported reset type 2 -> DN_INVALID");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, IdentityResetType::RestoreOutOfBox as u8) };
    assert_eq!(rc, DN_OK, "reset type 1 must succeed");
    assert_eq!(ctx.clears, 1, "reset type 1 must clear NV");
    assert_eq!(ctx.boi, None, "BOI must be cleared in NV");
    assert_eq!(ctx.resets, 1, "on_reset hook must be invoked");
    assert_eq!(
        ctx.last_reset,
        Some(IdentityResetType::RestoreOutOfBox as u8),
        "on_reset must receive reset type 1"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit must succeed");
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
#[derive(Default)]
struct ProfileAppCtx {
    flow: i16,
    setpoint: i16,
    resets: u32,
    last_reset: Option<u8>,
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn read_mfc_int(ctx: *mut c_void, out: *mut mfc::DnMfcIntInputs) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `ProfileAppCtx`.
    let app = unsafe { &*(ctx.cast::<ProfileAppCtx>()) };
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe {
        out.write(mfc::DnMfcIntInputs {
            status: 1,
            override_mode: 0,
            flow: app.flow,
            setpoint: app.setpoint,
            valve: 0,
        });
    }
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn read_emfc_int(
    ctx: *mut c_void,
    out: *mut emfc::DnEmfcIntInputs,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `ProfileAppCtx`.
    let app = unsafe { &*(ctx.cast::<ProfileAppCtx>()) };
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe {
        out.write(emfc::DnEmfcIntInputs {
            base: profiles::DnFlowIntInputs {
                status: 2,
                override_mode: 0,
                flow: app.flow,
                setpoint: app.setpoint,
                valve: 0,
            },
            pressure: 700,
            temperature: 300,
        });
    }
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn apply_profile_int(
    ctx: *mut c_void,
    upd: *const profiles::DnIntOutputUpdate,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `ProfileAppCtx`.
    let app = unsafe { &mut *(ctx.cast::<ProfileAppCtx>()) };
    // SAFETY: `upd` is a valid initialized struct pointer supplied by `ProfileBackend`.
    let upd = unsafe { &*upd };
    if upd.fields & profiles::DN_OUTPUT_SETPOINT != 0 {
        app.setpoint = upd.setpoint;
    }
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn on_profile_reset(ctx: *mut c_void, kind: DnResetType) {
    // SAFETY: Test binds `ctx` to stack-owned `ProfileAppCtx`.
    let app = unsafe { &mut *(ctx.cast::<ProfileAppCtx>()) };
    app.resets += 1;
    app.last_reset = Some(kind);
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
fn profile_device_hooks(ctx: &mut ProfileAppCtx) -> DnDeviceHooks {
    DnDeviceHooks {
        ctx: (&raw mut *ctx).cast(),
        nv_load: None,
        nv_save: None,
        nv_clear_all: None,
        identity_status: None,
        on_reset: Some(on_profile_reset),
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
fn profile_mfc_hooks(ctx: &mut ProfileAppCtx) -> mfc::DnMfcHooks {
    mfc::DnMfcHooks {
        ctx: (&raw mut *ctx).cast(),
        capabilities: profiles::DN_PROFILE_CAP_ACTUATOR,
        read_int_inputs: Some(read_mfc_int),
        apply_int_outputs: Some(apply_profile_int),
        ..mfc::DnMfcHooks::default()
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
fn profile_emfc_hooks(ctx: &mut ProfileAppCtx) -> emfc::DnEmfcHooks {
    emfc::DnEmfcHooks {
        ctx: (&raw mut *ctx).cast(),
        capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT & !profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(read_emfc_int),
        apply_int_outputs: Some(apply_profile_int),
        ..emfc::DnEmfcHooks::default()
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
#[test]
fn mfc_and_emfc_coexist_with_isolated_contexts_and_reset_kind() {
    let mut mfc_dev = zero_storage();
    let mut emfc_dev = zero_storage();
    let mut mfc_ctx = ProfileAppCtx {
        flow: 111,
        setpoint: 10,
        ..ProfileAppCtx::default()
    };
    let mut emfc_ctx = ProfileAppCtx {
        flow: 222,
        setpoint: 20,
        ..ProfileAppCtx::default()
    };
    let mfc_dev_hooks = profile_device_hooks(&mut mfc_ctx);
    let emfc_dev_hooks = profile_device_hooks(&mut emfc_ctx);
    let mfc_hooks = profile_mfc_hooks(&mut mfc_ctx);
    let emfc_hooks = profile_emfc_hooks(&mut emfc_ctx);
    let mfc_cfg = DnDeviceConfig {
        serial_number: 1,
        vendor_id: 1,
        product_code: 1,
        ..base_config(2, 0)
    };
    let emfc_cfg = DnDeviceConfig {
        mac_id: 3,
        serial_number: 2,
        ..mfc_cfg
    };

    let m = &raw mut mfc_dev;
    let e = &raw mut emfc_dev;
    // SAFETY: All storage, config, and hook pointers are stack-owned and disjoint.
    let rc = unsafe {
        dn_mfc_init(
            m,
            DN_DEVICE_STORAGE_BYTES,
            &raw const mfc_cfg,
            &raw const mfc_dev_hooks,
            &raw const mfc_hooks,
        )
    };
    assert_eq!(rc, DN_OK, "dn_mfc_init must succeed");
    // SAFETY: All storage, config, and hook pointers are stack-owned and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            e,
            DN_DEVICE_STORAGE_BYTES,
            &raw const emfc_cfg,
            &raw const emfc_dev_hooks,
            &raw const emfc_hooks,
        )
    };
    assert_eq!(rc, DN_OK, "dn_emfc_init must succeed");
    let mfc_name = b"My-MFC";
    // SAFETY: `m` is live and `mfc_name` is valid for `mfc_name.len()` bytes.
    let rc = unsafe { dn_device_set_product_name(m, mfc_name.as_ptr(), mfc_name.len()) };
    assert_eq!(rc, DN_OK, "setting MFC product name preserves reset hook");

    let mut out = [0u8; 16];
    // SAFETY: `m` is live.
    let res = unsafe { dispatch_raw(m, attr_req(0x0e, 4, 2, 3), &[], &mut out) };
    assert_eq!(res, (DN_OK, 3), "MFC Assembly 2 read -> 3 bytes");
    assert_eq!(i16::from_le_bytes([out[1], out[2]]), 111, "MFC flow");

    // SAFETY: `e` is live.
    let res = unsafe { dispatch_raw(e, attr_req(0x0e, 4, 21, 3), &[], &mut out) };
    assert_eq!(res, (DN_OK, 7), "EMFC Assembly 21 read -> 7 bytes");
    assert_eq!(i16::from_le_bytes([out[1], out[2]]), 222, "EMFC flow");
    assert_eq!(i16::from_le_bytes([out[3], out[4]]), 700, "EMFC pressure");
    assert_eq!(i16::from_le_bytes([out[5], out[6]]), 300, "EMFC temp");

    // SAFETY: `m` is live.
    let rc = unsafe { dn_device_reset(m, 0) };
    assert_eq!(rc, DN_OK, "MFC reset 0");
    assert_eq!(mfc_ctx.last_reset, Some(0), "MFC reset hook must fire");
    assert_eq!(emfc_ctx.resets, 0, "EMFC context must stay isolated");

    // SAFETY: `e` is live.
    let rc = unsafe { dn_device_reset(e, 1) };
    assert_eq!(rc, DN_OK, "EMFC reset 1");
    assert_eq!(emfc_ctx.last_reset, Some(1), "EMFC reset hook must fire");

    // SAFETY: `m` is live.
    let rc = unsafe { dn_device_deinit(m) };
    assert_eq!(rc, DN_OK, "MFC deinit");
    // SAFETY: `e` is live.
    let rc = unsafe { dn_device_deinit(e) };
    assert_eq!(rc, DN_OK, "EMFC deinit");
}

const HAS_TRANSPORT: bool = cfg!(any(feature = "group2-only", feature = "ucmm"));

fn expected_transport_status() -> DnStatus {
    if HAS_TRANSPORT {
        DN_OK
    } else {
        i32::from(CipGeneralStatusAbi::ServiceNotSupported as u8)
    }
}

const fn expected_initial_net_state() -> DnNetState {
    if HAS_TRANSPORT {
        DN_NET_CHECKING
    } else {
        DN_NET_AWAITING_IDENTITY
    }
}

#[test]
fn switch_ranges_are_checked_atomically_during_configuration_and_updates() {
    let mut storage = mem::MaybeUninit::<DnDeviceStorage>::zeroed();
    let device = storage.as_mut_ptr();
    let invalid = [(100, 1), (12, 10), (255, 255)];
    for (mac, baud) in invalid {
        for mode in [DN_SWITCH_SOFTWARE, DN_SWITCH_HARDWARE] {
            let cfg = DnDeviceConfig {
                switches: DnSwitchConfig {
                    mac_switch_mode: mode,
                    baud_switch_mode: mode,
                    mac_switch_value: mac,
                    baud_switch_value: baud,
                },
                ..base_config(10, 0)
            };
            // SAFETY: The failed initialization leaves this zeroed slot available.
            let rc = unsafe {
                dn_device_init(
                    device,
                    DN_DEVICE_STORAGE_BYTES,
                    &raw const cfg,
                    0x27,
                    ptr::null(),
                )
            };
            assert_eq!(
                rc, DN_INVALID,
                "invalid initial switch readings ({mac}, {baud})"
            );
        }
    }
    let cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_HARDWARE,
            baud_switch_mode: DN_SWITCH_HARDWARE,
            mac_switch_value: 10,
            baud_switch_value: 0,
        },
        ..base_config(10, 0)
    };
    // SAFETY: Storage is zeroed, aligned and disjoint from cfg.
    let rc = unsafe {
        dn_device_init(
            device,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK, "valid config after rejected initializations");
    // SAFETY: Live, exclusively accessed device.
    let rc = unsafe { dn_device_update_hardware_switches(device, 99, 9) };
    assert_eq!(rc, DN_OK, "upper endpoints are valid switch values");
    for (mac, baud) in invalid {
        // SAFETY: Live, exclusively accessed device.
        let rc = unsafe { dn_device_update_hardware_switches(device, mac, baud) };
        assert_eq!(rc, DN_INVALID, "invalid runtime readings ({mac}, {baud})");
    }
    for (attr, expected) in [(8, 99), (9, 9)] {
        let mut out = [0];
        // SAFETY: Live device with disjoint output buffer.
        let res = unsafe { dispatch_raw(device, attr_req(0x0E, 3, 1, attr), &[], &mut out) };
        assert_eq!(
            (res, out),
            ((DN_OK, 1), [expected]),
            "failed updates must preserve attribute {attr}"
        );
    }
    // SAFETY: No TX was submitted to a driver.
    let rc = unsafe { dn_device_deinit(device) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[test]
fn switch_config_validation_and_pgm_normalization() {
    let base_cfg = base_config(10, 0);
    let mut storage = zero_storage();
    let bad_default_cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_DEFAULT,
            baud_switch_mode: DN_SWITCH_DEFAULT,
            mac_switch_value: 5,
            baud_switch_value: 0,
        },
        ..base_cfg
    };
    let bad_mode_cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: 3,
            baud_switch_mode: DN_SWITCH_DEFAULT,
            mac_switch_value: 0,
            baud_switch_value: 0,
        },
        ..base_cfg
    };
    let pgm_hw_cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_HARDWARE,
            baud_switch_mode: DN_SWITCH_HARDWARE,
            mac_switch_value: 64,
            baud_switch_value: 3,
        },
        ..base_cfg
    };
    let s = &raw mut storage;

    // SAFETY: Testing null config pointer validation.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, ptr::null(), 0x27, ptr::null()) };
    assert_eq!(rc, DN_INVALID, "null config -> DN_INVALID");
    // SAFETY: Testing undersized storage check.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES - 1,
            &raw const base_cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_INVALID, "undersized storage -> DN_INVALID");
    // SAFETY: Testing non-zero default switch value validation.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const bad_default_cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_INVALID, "non-zero default switch -> DN_INVALID");
    // SAFETY: Testing invalid switch mode validation.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const bad_mode_cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_INVALID, "invalid switch mode -> DN_INVALID");
    // SAFETY: Valid PGM hardware switch config.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const pgm_hw_cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK, "PGM hardware switch init");

    let expected_net = expected_initial_net_state();
    let mut net_state = 0xffu8;
    let mut ind = DnIndicatorStatus::default();
    // SAFETY: `s` is live and disjoint from `net_state`.
    let rc = unsafe { dn_device_network_state(s, &raw mut net_state) };
    assert_eq!((rc, net_state), (DN_OK, expected_net), "initial net state");
    // SAFETY: Testing null indicator output pointer.
    let rc = unsafe { dn_device_indicator_status(s, ptr::null_mut()) };
    assert_eq!(rc, DN_INVALID, "null indicator -> DN_INVALID");
    // SAFETY: `s` is live and disjoint from `ind`.
    let rc = unsafe { dn_device_indicator_status(s, &raw mut ind) };
    assert_eq!(rc, DN_OK, "indicator status query");
    assert_eq!(
        (
            ind.net_state,
            ind.has_established_conn,
            ind.has_io_timed_out,
            ind.module_faults,
            ind.switch_mismatches,
        ),
        (expected_net, 0, 0, 0, 0),
        "initial indicator status must be clean"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

fn verify_bus_off_counter(s: *mut DnDeviceStorage) {
    let mut ind = DnIndicatorStatus::default();
    let mut buf = [0u8; 8];
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_bus_off(s) };
    assert_eq!(rc, DN_OK, "bus_off");
    // SAFETY: `s` is live and disjoint from `ind`.
    let rc = unsafe { dn_device_indicator_status(s, &raw mut ind) };
    assert_eq!(rc, DN_OK, "indicator after bus_off");
    let expected_fault = if HAS_TRANSPORT {
        DN_NET_FAULT
    } else {
        DN_NET_AWAITING_IDENTITY
    };
    assert_eq!(
        ind.net_state, expected_fault,
        "net_state after bus_off must match transport availability"
    );
    assert_eq!(
        (
            ind.module_faults & DN_MOD_FAULT_MAJOR_RECOVERABLE,
            ind.has_established_conn,
            ind.has_io_timed_out
        ),
        (0, 0, 0),
        "bus_off must not set major recoverable fault"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 3, 1, 4), &[], &mut buf) };
    assert_eq!((rc, buf[0]), (DN_OK, 1), "bus-off counter -> 1");
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 3, 1, 4), &[9u8], &mut []) };
    assert_eq!(rc, DN_OK, "writing bus-off counter");
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 3, 1, 4), &[], &mut buf) };
    assert_eq!((rc, buf[0]), (DN_OK, 0), "bus-off counter resets to 0");
}

#[test]
fn hardware_switches_mismatch_dial_back_and_bus_off_counter() {
    let mut storage = zero_storage();
    let hw_dev_cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_HARDWARE,
            baud_switch_mode: DN_SWITCH_HARDWARE,
            mac_switch_value: 12,
            baud_switch_value: 1,
        },
        ..base_config(10, 0)
    };
    let s = &raw mut storage;
    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const hw_dev_cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK, "hardware switch init");
    let (mut mac, mut baud, mut pending) = (0u8, 0u8, 0u8);
    // SAFETY: `s` is live and disjoint from stack locals.
    let r_mac = unsafe { dn_device_mac_id(s, &raw mut mac) };
    // SAFETY: `s` is live.
    let r_baud = unsafe { dn_device_baud_rate(s, &raw mut baud) };
    // SAFETY: `s` is live.
    let r_pend = unsafe { dn_device_pending_baud_rate(s, &raw mut pending) };
    assert_eq!((r_mac, r_baud, r_pend), (DN_OK, DN_OK, DN_OK), "queries");
    assert_eq!((mac, baud, pending), (12, 1, 1), "hardware switches apply");

    // Runtime Baud->PGM (3) does not raise baud_changed or mismatch.
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_update_hardware_switches(s, 12, 3) };
    assert_eq!(rc, DN_OK, "baud dial to PGM");
    let mut ind = DnIndicatorStatus::default();
    // SAFETY: `s` is live and disjoint from `ind`.
    let rc = unsafe { dn_device_indicator_status(s, &raw mut ind) };
    assert_eq!(rc, DN_OK, "indicator status");
    assert_eq!(ind.switch_mismatches, 0, "PGM baud dial has no mismatch");
    assert_eq!(ind.module_faults, 0, "PGM baud dial has no fault");

    // Runtime MAC=70 (PGM) & Baud=2 (valid != 1 -> live baud mismatch + Bit 8).
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_update_hardware_switches(s, 70, 2) };
    assert_eq!(rc, DN_OK, "updating switches to (70, 2)");
    let mut buf = [0u8; 8];
    for (attr, expected) in [(6u16, 1u8), (7, 1), (8, 70), (9, 2)] {
        // SAFETY: `s` is live.
        let res = unsafe { dispatch_raw(s, attr_req(0x0e, 3, 1, attr), &[], &mut buf) };
        assert_eq!(res, (DN_OK, 1), "DeviceNet switch attr {attr}");
        assert_eq!(buf[0], expected, "switch attr {attr} value");
    }
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 1, 1, 5), &[], &mut buf) };
    assert_eq!(rc, DN_OK, "Identity status read");
    let id_word = u16::from_le_bytes([buf[0], buf[1]]);
    assert_eq!(id_word & 0x0100, 0x0100, "minor recoverable bit 8");
    assert_eq!(id_word & 0xF20A, 0, "other fault/reserved bits clear");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_indicator_status(s, &raw mut ind) };
    assert_eq!(rc, DN_OK, "indicator after baud mismatch");
    assert_eq!(ind.switch_mismatches, DN_SWITCH_MISMATCH_BAUD, "baud bit");
    assert_eq!(
        ind.module_faults & DN_MOD_FAULT_MINOR_RECOVERABLE,
        DN_MOD_FAULT_MINOR_RECOVERABLE,
        "minor recoverable fault bit"
    );

    // Dial back to (12, 1) immediately clears Bit 8 and mismatch flags.
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_update_hardware_switches(s, 12, 1) };
    assert_eq!(rc, DN_OK, "dialing back switches");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_indicator_status(s, &raw mut ind) };
    assert_eq!(rc, DN_OK, "indicator after dial back");
    assert_eq!(
        (ind.switch_mismatches, ind.module_faults),
        (0, 0),
        "dial back clears mismatch and minor fault"
    );

    verify_bus_off_counter(s);
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[test]
fn software_switch_mode_loads_nv_and_updates_pending_baud_until_reset() {
    let mut storage = zero_storage();
    let sw_dev_cfg = DnDeviceConfig {
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_SOFTWARE,
            baud_switch_mode: DN_SWITCH_SOFTWARE,
            mac_switch_value: 64,
            baud_switch_value: 3,
        },
        ..base_config(10, 0)
    };
    let mut nv_ctx = NvAndProdCtx {
        boi: None,
        mac: Some(15),
        baud: Some(1),
        ..NvAndProdCtx::default()
    };
    let hooks = nv_only_hooks(&mut nv_ctx);
    let s = &raw mut storage;

    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const sw_dev_cfg,
            0x27,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "software switch init with NV hooks");
    let (mut mac, mut baud, mut pending) = (0u8, 0u8, 0u8);
    // SAFETY: `s` is live.
    let r_mac = unsafe { dn_device_mac_id(s, &raw mut mac) };
    // SAFETY: `s` is live.
    let r_baud = unsafe { dn_device_baud_rate(s, &raw mut baud) };
    // SAFETY: `s` is live.
    let r_pend = unsafe { dn_device_pending_baud_rate(s, &raw mut pending) };
    assert_eq!((r_mac, r_baud, r_pend), (DN_OK, DN_OK, DN_OK), "queries");
    assert_eq!((mac, baud, pending), (15, 1, 1), "NV values loaded");

    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 3, 1, 2), &[2u8], &mut []) };
    assert_eq!(rc, DN_OK, "setting baud attribute");
    assert_eq!(nv_ctx.baud, Some(2), "new baud persisted to NV");
    // SAFETY: `s` is live.
    let r_baud = unsafe { dn_device_baud_rate(s, &raw mut baud) };
    // SAFETY: `s` is live.
    let r_pend = unsafe { dn_device_pending_baud_rate(s, &raw mut pending) };
    assert_eq!((r_baud, r_pend), (DN_OK, DN_OK), "baud queries");
    assert_eq!((baud, pending), (1, 2), "pending baud awaits reset");

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, 0) };
    assert_eq!(rc, DN_OK, "reset 0");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_baud_rate(s, &raw mut baud) };
    assert_eq!((rc, baud), (DN_OK, 2), "pending baud applies on reset 0");

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, 1) };
    assert_eq!(rc, DN_OK, "reset 1");
    assert_eq!(nv_ctx.clears, 1, "reset 1 clears NV");
    // SAFETY: `s` is live.
    let r_mac = unsafe { dn_device_mac_id(s, &raw mut mac) };
    // SAFETY: `s` is live.
    let r_baud = unsafe { dn_device_baud_rate(s, &raw mut baud) };
    assert_eq!((r_mac, r_baud), (DN_OK, DN_OK), "post-reset queries");
    assert_eq!(
        (mac, baud),
        (63, 0),
        "software reset 1 restores the out-of-box MAC ID"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
struct CalPlant {
    sup_state: u8,
    cal_calls: u32,
    last_cal: Option<profiles::DnSensorCalibration>,
    gas_visits: core::cell::Cell<u32>,
    gas_error: core::cell::Cell<Option<CipError>>,
    gas_slots: [cip_semiconductor_objects::GasCalibrationSlot; 12],
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
impl Default for CalPlant {
    fn default() -> Self {
        use cip_semiconductor_objects::{GasCalibrationSlot, ShortText};
        let make = |inst: u16, gas: u16, sensor: u16, sym: &str| {
            GasCalibrationSlot::new(inst, gas, sensor)
                .with_symbol(ShortText::try_new(sym).expect("short gas symbol fits"))
        };
        Self {
            sup_state: 2,
            cal_calls: 0,
            last_cal: None,
            gas_visits: core::cell::Cell::new(0),
            gas_error: core::cell::Cell::new(None),
            gas_slots: [
                make(1, 13, 1, "N2"),
                make(2, 4, 1, "Ar"),
                make(3, 1, 2, "He"),
                make(4, 7, 2, "O2"),
                make(5, 19, 3, "H2"),
                make(6, 29, 3, "CO2"),
                make(7, 32, 1, "CH4"),
                make(8, 35, 1, "CF4"),
                make(9, 40, 1, "NH3"),
                make(10, 44, 1, "N2O"),
                make(11, 50, 1, "SF6"),
                make(12, 60, 1, "SiH4"),
            ],
        }
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_read_emfc_int(
    _ctx: *mut c_void,
    out: *mut emfc::DnEmfcIntInputs,
) -> DnCipStatus {
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe {
        out.write(emfc::DnEmfcIntInputs {
            base: profiles::DnFlowIntInputs {
                status: 1,
                override_mode: 0,
                flow: 100,
                setpoint: 100,
                valve: 50,
            },
            pressure: 200,
            temperature: 25,
        });
    }
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_apply_int(
    _ctx: *mut c_void,
    _upd: *const profiles::DnIntOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_read_std(
    ctx: *mut c_void,
    key: profiles::DnStandardKey,
    out: *mut mem::MaybeUninit<profiles::DnStandardValue>,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
    let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
    let val = match (key.class_id, key.instance_id, key.attribute_id) {
        (0x30, 1, 13) => cip_semiconductor_objects::StandardValue::ExceptionDetail(
            cip_semiconductor_objects::ExceptionDetail::emfc([0x01, 0x00], [0x02, 0x04], 0x55),
        ),
        (0x30, 1, 14) => cip_semiconductor_objects::StandardValue::ExceptionDetail(
            cip_semiconductor_objects::ExceptionDetail::emfc([0x00, 0x08], [0x01, 0x00], 0x11),
        ),
        (0x34, inst, attr) if inst >= 1 => {
            let path = ObjectPath {
                class: 0x34,
                instance: inst,
                attribute: Some(attr),
            };
            match cip_semiconductor_objects::read_gas_slot_attribute(&plant.gas_slots, path) {
                Ok(v) => v,
                Err(e) => return e.as_u8(),
            }
        }
        _ => return CipError::AttributeNotSupported.as_u8(),
    };
    let Ok(raw) = profiles::DnStandardValue::from_standard(val) else {
        return CipError::InvalidAttributeValue.as_u8();
    };
    // SAFETY: `out` is a valid local `MaybeUninit<DnStandardValue>` pointer supplied by `ProfileBackend`.
    unsafe { out.write(mem::MaybeUninit::new(raw)) };
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_visit_gases(
    ctx: *mut c_void,
    visit: profiles::DnGasCalibrationVisitFn,
    visit_ctx: *mut c_void,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
    let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
    plant.gas_visits.set(plant.gas_visits.get() + 1);
    if let Some(err) = plant.gas_error.get() {
        return err.as_u8();
    }
    for slot in &plant.gas_slots {
        let entry = profiles::DnGasCalibrationEntry {
            instance_id: slot.instance,
            gas_standard_number: slot.gas_standard_number,
            valid_sensor_instance: slot.valid_sensor_instance,
        };
        // SAFETY: `visit` and `visit_ctx` are valid for the duration of this synchronous callback.
        unsafe { visit(visit_ctx, &raw const entry) };
    }
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_sup_state(ctx: *mut c_void, out: *mut u8) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
    let plant = unsafe { &*(ctx.cast::<CalPlant>()) };
    // SAFETY: `out` is a valid local byte pointer supplied by `ProfileBackend`.
    unsafe { out.write(plant.sup_state) };
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_sup_cmd(ctx: *mut c_void, _service: u8, _id: u8, next: u8) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
    let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
    plant.sup_state = next;
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
unsafe extern "C" fn cal_on_sensor(
    ctx: *mut c_void,
    cmd: *const profiles::DnSensorCalibration,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CalPlant`.
    let plant = unsafe { &mut *(ctx.cast::<CalPlant>()) };
    plant.cal_calls += 1;
    // SAFETY: `cmd` is a valid initialized struct pointer supplied by `ProfileBackend`.
    plant.last_cal = Some(unsafe { cmd.read() });
    0
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
fn cal_hooks(plant: &mut CalPlant) -> emfc::DnEmfcHooks {
    emfc::DnEmfcHooks {
        ctx: (&raw mut *plant).cast(),
        capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT & !profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(cal_read_emfc_int),
        apply_int_outputs: Some(cal_apply_int),
        read_standard: Some(cal_read_std),
        visit_gas_calibrations: Some(cal_visit_gases),
        supervisor_state: Some(cal_sup_state),
        supervisor_command: Some(cal_sup_cmd),
        calibrate_sensor: Some(cal_on_sensor),
        ..emfc::DnEmfcHooks::default()
    }
}

#[cfg(all(feature = "mfc", feature = "emfc"))]
#[test]
fn sensor_calibration_12_gas_slots_and_supervisor_services_via_ffi() {
    let mut emfc = zero_storage();
    let cfg = DnDeviceConfig {
        serial_number: 77,
        product_code: 39,
        switches: DnSwitchConfig {
            mac_switch_mode: DN_SWITCH_HARDWARE,
            baud_switch_mode: DN_SWITCH_HARDWARE,
            mac_switch_value: 6,
            baud_switch_value: 2,
        },
        ..base_config(5, 0)
    };
    let mut plant = CalPlant::default();
    let hooks = cal_hooks(&mut plant);
    let e = &raw mut emfc;

    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            e,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "dn_emfc_init");
    let (mut mac, mut baud) = (0u8, 0u8);
    // SAFETY: `e` is live.
    let r_mac = unsafe { dn_device_mac_id(e, &raw mut mac) };
    // SAFETY: `e` is live.
    let r_baud = unsafe { dn_device_baud_rate(e, &raw mut baud) };
    assert_eq!((r_mac, r_baud, mac, baud), (DN_OK, DN_OK, 6, 2), "hw sw");

    let mut out = [0u8; 128];
    // SAFETY: `e` is live.
    let (rc, _) = unsafe { dispatch_raw(e, svc_req(0x4b, 0x31, 2), &[], &mut out) };
    assert_eq!(rc, DN_OK, "Zero_Adjust");
    let cal = plant.last_cal.expect("Zero_Adjust must invoke callback");
    assert_eq!(
        (cal.instance_id, cal.service, cal.target_kind),
        (2, 0x4b, profiles::DN_CAL_TARGET_NONE),
        "Zero_Adjust metadata"
    );

    // SAFETY: `e` is live.
    let (rc, _) =
        unsafe { dispatch_raw(e, svc_req(0x4c, 0x31, 1), &1234i16.to_le_bytes(), &mut out) };
    assert_eq!(rc, DN_OK, "Gain_Adjust INT");
    let cal = plant.last_cal.expect("Gain_Adjust must invoke callback");
    assert_eq!(
        (cal.instance_id, cal.service, cal.target_kind, cal.int_val),
        (1, 0x4c, profiles::DN_CAL_TARGET_INT, 1234),
        "Gain_Adjust metadata"
    );

    // 12 gas slots exceed the old 10-slot cap: 2 + 12 * 6 = 74 bytes.
    // SAFETY: `e` is live.
    let res = unsafe { dispatch_raw(e, svc_req(0x4b, 0x34, 0), &[], &mut out) };
    assert_eq!(res, (DN_OK, 74), "Get_All_Instances -> 12 slots");
    assert_eq!(u16::from_le_bytes([out[0], out[1]]), 12, "slot count 12");
    // SAFETY: `e` is live.
    let (rc, _) = unsafe { dispatch_raw(e, attr_req(0x0e, 0x34, 0, 2), &[], &mut out) };
    assert_eq!(rc, DN_OK, "Max Instance read");
    assert_eq!(u16::from_le_bytes([out[0], out[1]]), 12, "Max Instance 12");

    // SAFETY: `e` is live.
    let res = unsafe { dispatch_raw(e, attr_req(0x0e, 0x30, 1, 13), &[], &mut out) };
    assert_eq!(res, (DN_OK, 8), "Exception Detail Alarm -> 8 bytes");
    assert_eq!(
        out.get(..8),
        Some(&[2, 0x01, 0x00, 2, 0x02, 0x04, 1, 0][..]),
        "Table 6-39.10 requires zero for the EMFC manufacturer detail byte"
    );

    for (svc, expected_rc, expected_state) in [
        (0x06u8, DN_OK, 4u8),
        (0x4b, DN_OK, 5),
        (0x4c, DN_OK, 2),
        (0x06, DN_OK, 4),
        (0x07, DN_OK, 2),
        (0x4f, 0x08, 2),
        (0x05, DN_OK, 1),
        (0x4c, DN_OK, 1),
    ] {
        // SAFETY: `e` is live.
        let (rc, _) = unsafe { dispatch_raw(e, svc_req(svc, 0x30, 1), &[], &mut out) };
        assert_eq!(rc, expected_rc, "supervisor svc 0x{svc:02x} status");
        assert_eq!(plant.sup_state, expected_state, "sup state 0x{svc:02x}");
    }

    // SAFETY: `e` is live.
    let rc = unsafe { dn_device_deinit(e) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
#[test]
fn supervisor_io_callback_waits_for_valid_poll_data_and_respects_faults() {
    use core::cell::Cell;

    type Observer = Cell<(u8, u32)>;
    unsafe extern "C" fn state(ctx: *mut c_void, out: *mut u8) -> DnCipStatus {
        // SAFETY: The test registers a live Observer and the caller supplies a writable byte.
        let observer = unsafe { &*ctx.cast::<Observer>() };
        // SAFETY: The reader is called with a unique output pointer.
        unsafe { out.write(observer.get().0) };
        0
    }
    unsafe extern "C" fn notify(ctx: *mut c_void, next: u8) {
        // SAFETY: The registered Observer outlives the device and is accessed serially.
        let observer = unsafe { &*ctx.cast::<Observer>() };
        observer.set((next, observer.get().1 + 1));
    }
    unsafe extern "C" fn command(ctx: *mut c_void, _: u8, _: u8, next: u8) -> DnCipStatus {
        // SAFETY: Same context and lifetime as the I/O observer.
        unsafe { notify(ctx, next) };
        0
    }

    for (has_reader, abort) in [(true, true), (false, true), (false, false)] {
        let mut storage = mem::MaybeUninit::<DnDeviceStorage>::zeroed();
        let device = storage.as_mut_ptr();
        let observer = Observer::new((2, 0));
        let cfg = base_config(2, 0);
        let hooks = emfc::DnEmfcHooks {
            ctx: (&raw const observer).cast_mut().cast(),
            capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT & !profiles::DN_PROFILE_CAP_REAL,
            read_int_inputs: Some(cal_read_emfc_int),
            apply_int_outputs: Some(cal_apply_int),
            supervisor_state: has_reader.then_some(state),
            supervisor_command: Some(command),
            supervisor_io_state: Some(notify),
            ..emfc::DnEmfcHooks::default()
        };
        // SAFETY: Storage is aligned and zeroed. The callbacks use the live observer.
        let rc = unsafe {
            dn_emfc_init(
                device,
                DN_DEVICE_STORAGE_BYTES,
                &raw const cfg,
                ptr::null(),
                &raw const hooks,
            )
        };
        assert_eq!(rc, DN_OK, "EMFC init");
        // SAFETY: The device is live and the test simulates driver completions.
        unsafe { bring_online(device) };
        let exchange = |id, len, data| {
            let frame = DnCanFrame { id, len, data };
            // SAFETY: The device is live and the frame is disjoint.
            let (response, token) = unsafe { deliver_g2_and_peek_reply(device, frame) };
            // SAFETY: Complete the transmission using the freshly returned token.
            let rc = unsafe { dn_device_tx_complete(device, token, 1) };
            assert_eq!(rc, DN_OK, "reply transmission");
            response
        };
        let alloc = exchange(0x416, 6, [1, 0x4b, 3, 1, 3, 1, 0, 0]);
        assert_eq!(alloc.data[1], 0xcb, "allocate Explicit + Poll");
        let epr = exchange(0x414, 7, [1, 0x10, 5, 2, 9, 100, 0, 0]);
        assert_eq!(epr.data[1], 0x90, "establish Poll");
        exchange(0x415, 0, [0; 8]);
        assert_eq!(
            observer.get(),
            (2, 0),
            "opening and idle data must not start execution"
        );
        exchange(0x415, 2, [0; 8]);
        exchange(0x415, 2, [0; 8]);
        assert_eq!(
            observer.get(),
            (4, 1),
            "only the first valid output starts execution"
        );
        let expected = if has_reader {
            observer.set((5, 1)); // Device entered Abort before connection deletion.
            (5, 1)
        } else if abort {
            // SAFETY: Live device with no borrowed input or output.
            let (status, _) = unsafe { dispatch_raw(device, svc_req(0x4B, 0x30, 1), &[], &mut []) };
            assert_eq!(
                status, DN_OK,
                "explicit Abort must reach the command callback"
            );
            (5, 2)
        } else {
            // The connection survives an AutoReset timeout but execution stops.
            let wta = exchange(0x414, 6, [1, 0x10, 5, 2, 12, 2, 0, 0]);
            assert_eq!(wta.data[1], 0x90);
            // SAFETY: The simulated clock advances while all driver tokens are retired.
            let rc = unsafe { dn_device_on_time(device, 2400) };
            assert_eq!(rc, DN_OK);
            assert_eq!(observer.get(), (2, 2));
            let mut action = 0xff;
            // SAFETY: action and the live device are disjoint.
            let rc = unsafe { dn_device_take_timeout(device, 2, &raw mut action) };
            assert_eq!((rc, action), (DN_OK, 2));
            exchange(0x415, 2, [0; 8]);
            assert_eq!(observer.get(), (4, 3));
            (2, 4)
        };
        let release = exchange(0x416, 5, [1, 0x4c, 3, 1, 3, 0, 0, 0]);
        assert_eq!(release.data[1], 0xcc, "release connections");
        assert_eq!(
            observer.get(),
            expected,
            "closing only takes an executing device to Idle"
        );
        // SAFETY: The simulated driver retired all TX tokens.
        let rc = unsafe { dn_device_deinit(device) };
        assert_eq!(rc, DN_OK, "EMFC deinit");
    }
}

struct ReentryCtx {
    storage: *mut DnDeviceStorage,
    state_rc: DnStatus,
    time_rc: DnStatus,
    deinit_rc: DnStatus,
    dispatch_rc: DnStatus,
    sentinel_written: usize,
}

unsafe extern "C" fn status_with_reentry(ctx: *mut c_void) -> u16 {
    // SAFETY: Test binds `ctx` to stack-owned `ReentryCtx` for the duration of the test.
    let c = unsafe { &mut *(ctx.cast::<ReentryCtx>()) };
    let mut net_state = 0xaa;
    let req = attr_req(0x0e, 1, 1, 1);
    let mut uninit_out = mem::MaybeUninit::<[u8; 16]>::uninit();
    // SAFETY: Reentrant calls on active `storage` must soundly observe `IN_CALL` and
    // return `DN_BUSY` without creating overlapping `&mut` borrows or touching outputs.
    c.state_rc = unsafe { dn_device_network_state(c.storage, &raw mut net_state) };
    // SAFETY: Same reentrancy guard contract.
    c.time_rc = unsafe { dn_device_on_time(c.storage, 42) };
    // SAFETY: Same reentrancy guard contract.
    c.deinit_rc = unsafe { dn_device_deinit(c.storage) };
    // SAFETY: Same reentrancy guard contract.
    c.dispatch_rc = unsafe {
        dn_device_dispatch(
            c.storage,
            &raw const req,
            ptr::null(),
            0,
            uninit_out.as_mut_ptr().cast(),
            16,
            &raw mut c.sentinel_written,
        )
    };
    assert_eq!(net_state, 0xaa, "reentrant call must not touch net_state");
    0x0100
}

#[test]
fn reentrant_callbacks_return_busy_without_aliasing_state_or_touching_outputs() {
    let mut storage = zero_storage();
    let cfg = DnDeviceConfig {
        serial_number: 1,
        vendor_id: 2,
        product_code: 3,
        ..base_config(4, 0)
    };
    let mut ctx = ReentryCtx {
        storage: &raw mut storage,
        state_rc: 0,
        time_rc: 0,
        deinit_rc: 0,
        dispatch_rc: 0,
        sentinel_written: 0xbeef,
    };
    let hooks = DnDeviceHooks {
        ctx: (&raw mut ctx).cast(),
        nv_load: None,
        nv_save: None,
        nv_clear_all: None,
        identity_status: Some(status_with_reentry),
        on_reset: None,
    };
    let req_status = attr_req(0x0e, 1, 1, 5);
    let mut out = mem::MaybeUninit::<[u8; 8]>::uninit();
    let mut written = 0usize;
    let s = &raw mut storage;

    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0x1a,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "init with reentrant hook");
    // SAFETY: `s` is live and disjoint from `out` and `written`.
    let rc = unsafe {
        dn_device_dispatch(
            s,
            &raw const req_status,
            ptr::null(),
            0,
            out.as_mut_ptr().cast(),
            8,
            &raw mut written,
        )
    };
    assert_eq!(rc, DN_OK, "dispatch triggering status_with_reentry");
    assert_eq!(written, 2, "status word must be 2 bytes");
    let out_ptr = out.as_ptr().cast::<u8>();
    // SAFETY: First byte of `out` was initialized by `dn_device_dispatch`.
    let b0 = unsafe { out_ptr.read() };
    // SAFETY: `out` is 8 bytes long so offset 1 is in bounds.
    let p1 = unsafe { out_ptr.add(1) };
    // SAFETY: Second byte of `out` was initialized by `dn_device_dispatch`.
    let b1 = unsafe { p1.read() };
    assert_eq!(
        u16::from_le_bytes([b0, b1]) & 0x0100,
        0x0100,
        "hook status bit must be reflected"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
    assert_eq!(ctx.state_rc, DN_BUSY, "reentrant network_state -> DN_BUSY");
    assert_eq!(ctx.time_rc, DN_BUSY, "reentrant on_time -> DN_BUSY");
    assert_eq!(ctx.deinit_rc, DN_BUSY, "reentrant deinit -> DN_BUSY");
    assert_eq!(ctx.dispatch_rc, DN_BUSY, "reentrant dispatch -> DN_BUSY");
    assert_eq!(
        ctx.sentinel_written, 0xbeef,
        "reentrant dispatch must not touch written"
    );
}

unsafe fn read_u16_le_pair(ptr: *const u8) -> u16 {
    // SAFETY: Caller guarantees first byte is initialized.
    let lo = unsafe { ptr.read() };
    // SAFETY: Caller guarantees at least 2 bytes are allocated.
    let p1 = unsafe { ptr.add(1) };
    // SAFETY: Caller guarantees second byte is initialized.
    let hi = unsafe { p1.read() };
    u16::from_le_bytes([lo, hi])
}

#[test]
fn uninitialized_dispatch_output_buffers_handle_small_large_and_inactive_storage() {
    let mut storage = zero_storage();
    let req_vendor = attr_req(0x0e, 1, 1, 1);
    let mut small_uninit = mem::MaybeUninit::<[u8; 16]>::uninit();
    let mut large_uninit = mem::MaybeUninit::<[u8; 2048]>::uninit();
    let mut written = 0xdeadusize;
    let s = &raw mut storage;

    // SAFETY: Uninitialized storage must return `DN_STATE` without writing `written`.
    let rc = unsafe {
        dn_device_dispatch(
            s,
            &raw const req_vendor,
            ptr::null(),
            0,
            small_uninit.as_mut_ptr().cast(),
            16,
            &raw mut written,
        )
    };
    assert_eq!(rc, DN_STATE, "inactive dispatch -> DN_STATE");
    assert_eq!(written, 0xdeadusize, "inactive dispatch preserves written");

    let cfg = DnDeviceConfig {
        serial_number: 1,
        vendor_id: 0x1234,
        product_code: 3,
        ..base_config(4, 0)
    };
    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0x1a,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK, "init");
    // SAFETY: `s` is live and disjoint from `small_uninit` and `written`.
    let rc = unsafe {
        dn_device_dispatch(
            s,
            &raw const req_vendor,
            ptr::null(),
            0,
            small_uninit.as_mut_ptr().cast(),
            16,
            &raw mut written,
        )
    };
    assert_eq!((rc, written), (DN_OK, 2), "small uninit dispatch");
    // SAFETY: First 2 bytes of `small_uninit` were initialized by `dn_device_dispatch`.
    let small_vid = unsafe { read_u16_le_pair(small_uninit.as_ptr().cast::<u8>()) };
    assert_eq!(small_vid, 0x1234, "small vendor ID");

    // Large output buffer (> 1024 bytes) exercises bounded zeroing prefix.
    // SAFETY: `s` is live and disjoint from `large_uninit` and `written`.
    let rc = unsafe {
        dn_device_dispatch(
            s,
            &raw const req_vendor,
            ptr::null(),
            0,
            large_uninit.as_mut_ptr().cast(),
            2048,
            &raw mut written,
        )
    };
    assert_eq!((rc, written), (DN_OK, 2), "large uninit dispatch");
    // SAFETY: First 2 bytes of `large_uninit` were initialized by `dn_device_dispatch`.
    let large_vid = unsafe { read_u16_le_pair(large_uninit.as_ptr().cast::<u8>()) };
    assert_eq!(large_vid, 0x1234, "large vendor ID");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
struct VendorState {
    mode: u8,
    sp: f32,
    last_read_inst: u16,
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn noop_emfc_int(
    _ctx: *mut c_void,
    _out: *mut emfc::DnEmfcIntInputs,
) -> DnCipStatus {
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn noop_apply_int(
    _ctx: *mut c_void,
    _upd: *const profiles::DnIntOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn noop_emfc_real(
    _ctx: *mut c_void,
    _out: *mut emfc::DnEmfcRealInputs,
) -> DnCipStatus {
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn noop_apply_real(
    _ctx: *mut c_void,
    _upd: *const profiles::DnRealOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn read_vendor_asm(
    ctx: *mut c_void,
    inst: u16,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `VendorState` for the lifetime of the device.
    let st = unsafe { &mut *ctx.cast::<VendorState>() };
    st.last_read_inst = inst;
    let need = match inst {
        0x64 => 32,
        0x65 => 5,
        0x66 => 20,
        _ => return CipGeneralStatusAbi::ObjectDoesNotExist as u8,
    };
    if cap < need {
        return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
    }
    // SAFETY: `out` points to `cap >= need` writable bytes supplied by `ProfileBackend`.
    let buf = unsafe { slice::from_raw_parts_mut(out, need) };
    match inst {
        0x64 => {
            for (i, ch) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let val = 1.0f32 + f32::from(u8::try_from(i).expect("index <= 7 fits in u8"));
                ch.copy_from_slice(&val.to_le_bytes());
            }
        }
        0x65 => {
            if let Some(first) = buf.first_mut() {
                *first = st.mode;
            }
            if let Some(rest) = buf.get_mut(1..5) {
                rest.copy_from_slice(&st.sp.to_le_bytes());
            }
        }
        0x66 => {
            for (i, ch) in buf.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let val = 10.0f32 + f32::from(u8::try_from(i).expect("index <= 4 fits in u8"));
                ch.copy_from_slice(&val.to_le_bytes());
            }
        }
        _ => unreachable!(),
    }
    // SAFETY: `out_len` is a valid local `usize` pointer supplied by `ProfileBackend`.
    unsafe { *out_len = need };
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
unsafe extern "C" fn write_vendor_asm(
    ctx: *mut c_void,
    inst: u16,
    data: *const u8,
    len: usize,
) -> DnCipStatus {
    if inst != 0x65 || len != 5 {
        return CipGeneralStatusAbi::InvalidAttributeValue as u8;
    }
    // SAFETY: `len == 5` guarantees `data` points to 5 initialized readable bytes.
    let bytes = unsafe { slice::from_raw_parts(data, 5) };
    let sp = f32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
    if !sp.is_finite() {
        return CipGeneralStatusAbi::InvalidAttributeValue as u8;
    }
    // SAFETY: Test binds `ctx` to stack-owned `VendorState` for the lifetime of the device.
    let st = unsafe { &mut *ctx.cast::<VendorState>() };
    st.mode = bytes[0];
    st.sp = sp;
    0
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
const VENDOR_SPECS: [DnAssemblySpec; 3] = [
    DnAssemblySpec {
        instance_id: 0x64,
        direction: DN_IO_DIR_INPUT,
        byte_len: 32,
    },
    DnAssemblySpec {
        instance_id: 0x65,
        direction: DN_IO_DIR_OUTPUT,
        byte_len: 5,
    },
    DnAssemblySpec {
        instance_id: 0x66,
        direction: DN_IO_DIR_INPUT,
        byte_len: 20,
    },
];

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
fn verify_emfc_vendor_assembly_registration(s: *mut DnDeviceStorage, st: &mut VendorState) {
    let bad_low = DnAssemblySpec {
        instance_id: 99,
        direction: DN_IO_DIR_INPUT,
        byte_len: 4,
    };
    let bad_high = DnAssemblySpec {
        instance_id: 200,
        direction: DN_IO_DIR_INPUT,
        byte_len: 4,
    };
    let bad_low_hooks = DnAssemblyHooks {
        ctx: (&raw mut *st).cast(),
        assemblies: &raw const bad_low,
        assembly_count: 1,
        read_assembly: Some(read_vendor_asm),
        write_assembly: None,
    };
    let bad_high_hooks = DnAssemblyHooks {
        assemblies: &raw const bad_high,
        ..bad_low_hooks
    };
    let good_asm_hooks = DnAssemblyHooks {
        ctx: (&raw mut *st).cast(),
        assemblies: VENDOR_SPECS.as_ptr(),
        assembly_count: VENDOR_SPECS.len(),
        read_assembly: Some(read_vendor_asm),
        write_assembly: Some(write_vendor_asm),
    };

    // Selecting standard REAL assemblies must NOT lock vendor assembly registration.
    #[cfg(feature = "poll")]
    {
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 23, 19) };
        assert_eq!(
            rc,
            expected_transport_status(),
            "selecting standard REAL Poll pair"
        );
    }

    // SAFETY: Invalid vendor assembly IDs (< 100 or > 199) must be rejected on EMFC.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const bad_low_hooks) };
    assert_eq!(rc, DN_INVALID, "vendor assembly ID < 100 rejected on EMFC");
    // SAFETY: Invalid vendor assembly ID (> 199) must be rejected on EMFC.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const bad_high_hooks) };
    assert_eq!(rc, DN_INVALID, "vendor assembly ID > 199 rejected on EMFC");

    // SAFETY: Valid vendor assemblies register via unified dn_device_set_assemblies.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const good_asm_hooks) };
    assert_eq!(rc, DN_OK, "dn_device_set_assemblies on EMFC must succeed");

    let mut out = [0u8; 64];
    let req = attr_req(
        service::GET_ATTRIBUTE_SINGLE,
        class_id::ASSEMBLY,
        0x64,
        attr::assembly::DATA,
    );
    // SAFETY: `s` is live.
    let reply = unsafe { dispatch_raw(s, req, &[], &mut out) };
    assert_eq!(reply, (DN_OK, 32), "vendor assembly 0x64 -> 32 bytes");
    assert_eq!(
        st.last_read_inst, 0x64,
        "assembly callback must receive DnAssemblyHooks.ctx"
    );
    assert_eq!(
        f32::from_le_bytes([out[0], out[1], out[2], out[3]]).to_bits(),
        1.0f32.to_bits(),
        "first float must be 1.0"
    );
    assert_eq!(
        f32::from_le_bytes([out[28], out[29], out[30], out[31]]).to_bits(),
        8.0f32.to_bits(),
        "last float must be 8.0"
    );
    #[cfg(feature = "poll")]
    {
        // SAFETY: `s` is live.
        let rc =
            unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 0x64, 0x65) };
        assert_eq!(
            rc,
            expected_transport_status(),
            "selecting vendor assemblies for Poll"
        );
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_assemblies(s, &raw const good_asm_hooks) };
        assert_eq!(
            rc,
            if HAS_TRANSPORT { DN_STATE } else { DN_OK },
            "only a successful vendor assembly binding locks the table"
        );
    }
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
#[test]
fn vendor_assemblies_ffi_and_stack_version_prefix() {
    use crate::{dn_emfc_init, dn_stack_version, dn_stack_version_len};

    let ver_ptr = dn_stack_version();
    // SAFETY: `dn_stack_version()` returns a static NUL-terminated string of `dn_stack_version_len()` bytes.
    let ver_bytes = unsafe { slice::from_raw_parts(ver_ptr.cast::<u8>(), dn_stack_version_len()) };
    let version_text = core::str::from_utf8(ver_bytes).expect("stack version must be valid UTF-8");
    assert!(
        version_text.starts_with("devicenet-rs ")
            && version_text.contains(env!("CARGO_PKG_VERSION")),
        "stack version `{version_text}` must include `devicenet-rs` and CARGO_PKG_VERSION"
    );

    let mut st = VendorState {
        mode: 0,
        sp: 0.0,
        last_read_inst: 0,
    };
    let mut storage = zero_storage();
    let cfg = DnDeviceConfig {
        serial_number: 7,
        vendor_id: 0x0715,
        product_code: 115,
        minor_revision: 1,
        ..base_config(2, 2)
    };
    // Deliberately pass a null profile ctx while passing `&mut st` in `DnAssemblyHooks.ctx`
    // to prove unified `dn_device_set_assemblies` forwards its own `ctx` on EMFC.
    let emfc_hooks = emfc::DnEmfcHooks {
        ctx: ptr::null_mut(),
        capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT | profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(noop_emfc_int),
        apply_int_outputs: Some(noop_apply_int),
        read_real_inputs: Some(noop_emfc_real),
        apply_real_outputs: Some(noop_apply_real),
        ..emfc::DnEmfcHooks::default()
    };
    let s = &raw mut storage;

    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const emfc_hooks,
        )
    };
    assert_eq!(rc, DN_OK, "dn_emfc_init must succeed");

    verify_emfc_vendor_assembly_registration(s, &mut st);

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(feature = "mfc")]
struct FaultyProfileCtx {
    int_status: core::cell::Cell<DnCipStatus>,
    override_mode: core::cell::Cell<u8>,
    real_flow: core::cell::Cell<f32>,
}

#[cfg(feature = "mfc")]
unsafe extern "C" fn faulty_read_int(
    ctx: *mut c_void,
    out: *mut mfc::DnMfcIntInputs,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `FaultyProfileCtx`.
    let st = unsafe { &*(ctx.cast::<FaultyProfileCtx>()) };
    let status = st.int_status.get();
    if status != 0 {
        return status;
    }
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe {
        out.write(mfc::DnMfcIntInputs {
            status: 0,
            override_mode: st.override_mode.get(),
            flow: 10,
            setpoint: 20,
            valve: 30,
        });
    }
    0
}

#[cfg(feature = "mfc")]
unsafe extern "C" fn faulty_read_real(
    ctx: *mut c_void,
    out: *mut mfc::DnMfcRealInputs,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `FaultyProfileCtx`.
    let st = unsafe { &*(ctx.cast::<FaultyProfileCtx>()) };
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe {
        out.write(mfc::DnMfcRealInputs {
            status: 0,
            override_mode: 0,
            flow: st.real_flow.get(),
            setpoint: 1.0,
            valve: 0.5,
        });
    }
    0
}

#[cfg(feature = "mfc")]
unsafe extern "C" fn faulty_apply_int(
    _ctx: *mut c_void,
    _upd: *const profiles::DnIntOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(feature = "mfc")]
unsafe extern "C" fn faulty_apply_real(
    _ctx: *mut c_void,
    _upd: *const profiles::DnRealOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(feature = "mfc")]
#[test]
fn profile_hook_pairs_reject_partial_registration_and_enable_real_together() {
    let mut storage = mem::MaybeUninit::<DnDeviceStorage>::zeroed();
    let device = storage.as_mut_ptr();
    let config = base_config(7, 0);
    let ctx = FaultyProfileCtx {
        int_status: core::cell::Cell::new(0),
        override_mode: core::cell::Cell::new(0),
        real_flow: core::cell::Cell::new(3.5),
    };
    let int_only = mfc::DnMfcHooks {
        ctx: (&raw const ctx).cast_mut().cast(),
        capabilities: 0,
        read_int_inputs: Some(faulty_read_int),
        apply_int_outputs: Some(faulty_apply_int),
        ..mfc::DnMfcHooks::default()
    };
    let init = |hooks: &mfc::DnMfcHooks| {
        // SAFETY: The slot and callback context stay live at fixed addresses,
        // and the configuration and borrowed hook table are disjoint from both.
        unsafe {
            dn_mfc_init(
                device,
                DN_DEVICE_STORAGE_BYTES,
                &raw const config,
                ptr::null(),
                hooks,
            )
        }
    };

    for invalid in [
        mfc::DnMfcHooks {
            read_int_inputs: None,
            ..int_only
        },
        mfc::DnMfcHooks {
            apply_int_outputs: None,
            ..int_only
        },
        mfc::DnMfcHooks {
            capabilities: 0x80,
            ..int_only
        },
        mfc::DnMfcHooks {
            capabilities: profiles::DN_PROFILE_CAP_REAL,
            ..int_only
        },
        mfc::DnMfcHooks {
            read_real_inputs: Some(faulty_read_real),
            ..int_only
        },
        mfc::DnMfcHooks {
            apply_real_outputs: Some(faulty_apply_real),
            ..int_only
        },
    ] {
        assert_eq!(init(&invalid), DN_INVALID);
    }
    let paired = mfc::DnMfcHooks {
        read_real_inputs: Some(faulty_read_real),
        apply_real_outputs: Some(faulty_apply_real),
        ..int_only
    };
    assert_eq!(
        init(&paired),
        DN_OK,
        "failed registration must leave the slot reusable"
    );
    let mut out = [0u8; 5];
    // SAFETY: The device is live, all buffers are disjoint, and no TX is in flight.
    let result = unsafe { dispatch_raw(device, attr_req(0x0e, 4, 14, 3), &[], &mut out) };
    assert_eq!(result, (DN_OK, 5));
    assert_eq!(
        &out[1..],
        &3.5f32.to_le_bytes(),
        "REAL pair enables Assembly 14 even without the capability bit"
    );
    // SAFETY: The final call is serialized and retires this handle.
    assert_eq!(unsafe { dn_device_deinit(device) }, DN_OK);
}

#[cfg(feature = "mfc")]
#[test]
fn profile_inputs_propagate_errors_invalid_override_and_non_finite_reals() {
    let mut storage = zero_storage();
    let cfg = base_config(7, 0);
    let ctx = FaultyProfileCtx {
        int_status: core::cell::Cell::new(CipGeneralStatusAbi::ObjectStateConflict as u8),
        override_mode: core::cell::Cell::new(0),
        real_flow: core::cell::Cell::new(f32::NAN),
    };
    let hooks = mfc::DnMfcHooks {
        ctx: (&raw const ctx).cast_mut().cast(),
        capabilities: profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(faulty_read_int),
        apply_int_outputs: Some(faulty_apply_int),
        read_real_inputs: Some(faulty_read_real),
        apply_real_outputs: Some(faulty_apply_real),
        ..mfc::DnMfcHooks::default()
    };
    let s = &raw mut storage;
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_mfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "MFC init with REAL hooks");

    let mut out = [0u8; 32];
    // 1. Direct CIP status from read_int_inputs must propagate (not swallow to Default).
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 4, 2, 3), &[], &mut out) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::ObjectStateConflict as u8),
        "non-zero CIP status from read_int_inputs must propagate"
    );

    // 2. Invalid override_mode (99) must fail with InvalidAttributeValue (0x09).
    ctx.int_status.set(0);
    ctx.override_mode.set(99);
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 4, 2, 3), &[], &mut out) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::InvalidAttributeValue as u8),
        "invalid override_mode -> InvalidAttributeValue (0x09)"
    );

    // 3. Non-finite f32 (NaN) in REAL inputs must fail with InvalidAttributeValue (0x09).
    #[cfg(feature = "poll")]
    {
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 14, 19) };
        assert_eq!(rc, expected_transport_status(), "selecting REAL assemblies");
    }
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 4, 14, 3), &[], &mut out) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::InvalidAttributeValue as u8),
        "NaN flow -> InvalidAttributeValue (0x09)"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[test]
fn cos_sample_period_zero_and_boi_query_behave_consistently() {
    let mut storage = zero_storage();
    let cfg = base_config(8, 0);
    let mut nv_ctx = NvAndProdCtx::default();
    let hooks = nv_only_hooks(&mut nv_ctx);
    let s = &raw mut storage;
    // SAFETY: Stack-owned storage, config, and NV hooks are valid and disjoint.
    let rc = unsafe {
        dn_device_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "init with cos_sample_period_ms = 0");
    let expected_cos_rc = if cfg!(any(feature = "cos", feature = "cyclic")) {
        expected_transport_status()
    } else {
        i32::from(CipGeneralStatusAbi::ServiceNotSupported as u8)
    };
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_set_cos_sample_period_ms(s, 20) };
    assert_eq!(rc, expected_cos_rc, "positive COS sample period");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_set_cos_sample_period_ms(s, 0) };
    assert_eq!(
        rc, expected_cos_rc,
        "COS sample period back to 0 (notify-only)"
    );

    let mut boi = 0xffu8;
    // SAFETY: `s` is live and disjoint from `boi`.
    let rc = unsafe { dn_device_boi(s, &raw mut boi) };
    assert_eq!((rc, boi), (DN_OK, 0), "default BOI is Hold (0)");
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 3, 1, 3), &[1u8], &mut []) };
    assert_eq!(rc, DN_OK, "setting BOI=1 via CIP");
    // SAFETY: `s` is live and disjoint from `boi`.
    let rc = unsafe { dn_device_boi(s, &raw mut boi) };
    assert_eq!((rc, boi), (DN_OK, 1), "updated BOI is ResetAndResume (1)");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(feature = "custom-objects")]
#[derive(Default)]
struct CustomTestCtx {
    reg_u16: u16,
    input_bytes: [u8; 4],
    output_bytes: [u8; 2],
    custom_calls: u32,
    asm_reads: u32,
    asm_writes: u32,
    attr_reads: u32,
    attr_writes: u32,
    id_attr100: u16,
    id_attr101: u16,
    sensor_fs: [u16; 3],
    return_overflow: bool,
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn custom_dispatch_cb(
    ctx: *mut c_void,
    req: *const DnRequest,
    in_data: *const u8,
    in_len: usize,
    out_data: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
    out_additional: *mut u8,
    out_has_additional: *mut u8,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomTestCtx`.
    let state = unsafe { &mut *(ctx.cast::<CustomTestCtx>()) };
    // SAFETY: `req` points to a valid initialized `DnRequest`.
    let req = unsafe { req.read() };
    state.custom_calls += 1;
    if state.return_overflow {
        // SAFETY: `out_len` is valid and writable.
        unsafe { out_len.write(out_cap + 1) };
        return 0;
    }
    if req.instance_id != 1 {
        // SAFETY: `out_additional` is valid and writable.
        unsafe { out_additional.write(0x42) };
        // SAFETY: `out_has_additional` is valid and writable.
        unsafe { out_has_additional.write(1) };
        return CipGeneralStatusAbi::ObjectDoesNotExist as u8;
    }
    match (req.service, req.has_attribute, req.attribute_id) {
        (0x0E, 1, 1) => {
            if out_cap < 2 || out_data.is_null() {
                return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
            }
            let bytes = state.reg_u16.to_le_bytes();
            // SAFETY: `out_data` is non-null and valid for at least 2 bytes.
            unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out_data, 2) };
            // SAFETY: `out_len` is valid and writable.
            unsafe { out_len.write(2) };
            0
        }
        (0x10, 1, 1) => {
            if in_len < 2 || in_data.is_null() {
                return CipGeneralStatusAbi::NotEnoughData as u8;
            }
            if in_len > 2 {
                return CipGeneralStatusAbi::TooMuchData as u8;
            }
            let mut bytes = [0u8; 2];
            // SAFETY: `in_data` is non-null and valid for 2 readable bytes.
            unsafe { ptr::copy_nonoverlapping(in_data, bytes.as_mut_ptr(), 2) };
            state.reg_u16 = u16::from_le_bytes(bytes);
            // SAFETY: `out_len` is valid and writable.
            unsafe { out_len.write(0) };
            0
        }
        (0x4B, 0, _) => {
            if out_cap < 1 || out_data.is_null() {
                return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
            }
            // SAFETY: `out_data` is valid for at least 1 byte.
            unsafe { out_data.write(0xA5) };
            // SAFETY: `out_len` is valid and writable.
            unsafe { out_len.write(1) };
            0
        }
        _ => CipGeneralStatusAbi::AttributeNotSupported as u8,
    }
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn custom_attr_read_cb(
    ctx: *mut c_void,
    class_id: u16,
    instance_id: u16,
    attr_id: u16,
    out_data: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomTestCtx`.
    let state = unsafe { &mut *(ctx.cast::<CustomTestCtx>()) };
    state.attr_reads += 1;
    if state.return_overflow {
        // SAFETY: `out_len` is valid and writable.
        unsafe { out_len.write(out_cap + 1) };
        return 0;
    }
    let val = match (class_id, instance_id, attr_id) {
        (0x01, 1, 100) => state.id_attr100,
        (0x01, 1, 101) => state.id_attr101,
        (0x05, inst, 100) => 0x0500 | inst,
        (0x31, inst @ 1..=3, 110) => state.sensor_fs[usize::from(inst - 1)],
        _ => return CipGeneralStatusAbi::ObjectDoesNotExist as u8,
    };
    if out_cap < 2 || out_data.is_null() {
        return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
    }
    let bytes = val.to_le_bytes();
    // SAFETY: `out_data` is non-null and valid for at least 2 writable bytes.
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), out_data, 2) };
    // SAFETY: `out_len` is valid and writable.
    unsafe { out_len.write(2) };
    0
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn custom_attr_write_cb(
    ctx: *mut c_void,
    class_id: u16,
    instance_id: u16,
    attr_id: u16,
    data: *const u8,
    len: usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomTestCtx`.
    let state = unsafe { &mut *(ctx.cast::<CustomTestCtx>()) };
    state.attr_writes += 1;
    if len < 2 || data.is_null() {
        return CipGeneralStatusAbi::NotEnoughData as u8;
    }
    if len > 2 {
        return CipGeneralStatusAbi::TooMuchData as u8;
    }
    let mut bytes = [0u8; 2];
    // SAFETY: `data` is non-null and valid for 2 readable bytes.
    unsafe { ptr::copy_nonoverlapping(data, bytes.as_mut_ptr(), 2) };
    let val = u16::from_le_bytes(bytes);
    match (class_id, instance_id, attr_id) {
        (0x01, 1, 101) => state.id_attr101 = val,
        (0x31, inst @ 1..=3, 110) => state.sensor_fs[usize::from(inst - 1)] = val,
        _ => return CipGeneralStatusAbi::ObjectDoesNotExist as u8,
    }
    0
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn generic_asm_read(
    ctx: *mut c_void,
    instance_id: u16,
    out: *mut u8,
    cap: usize,
    written: *mut usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomTestCtx`.
    let state = unsafe { &mut *(ctx.cast::<CustomTestCtx>()) };
    state.asm_reads += 1;
    let src: &[u8] = match instance_id {
        100 => &state.input_bytes,
        101 => &state.output_bytes,
        _ => return CipGeneralStatusAbi::ObjectDoesNotExist as u8,
    };
    if cap < src.len() {
        return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
    }
    // SAFETY: `out` is valid for `cap >= src.len()` writable bytes.
    unsafe { ptr::copy_nonoverlapping(src.as_ptr(), out, src.len()) };
    // SAFETY: `written` is valid and writable.
    unsafe { written.write(src.len()) };
    0
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn generic_asm_write(
    ctx: *mut c_void,
    instance_id: u16,
    data: *const u8,
    len: usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomTestCtx`.
    let state = unsafe { &mut *(ctx.cast::<CustomTestCtx>()) };
    if instance_id != 101 || len != state.output_bytes.len() {
        return CipGeneralStatusAbi::InvalidAttributeValue as u8;
    }
    state.asm_writes += 1;
    // SAFETY: `data` is valid for `len == 2` readable bytes.
    unsafe { ptr::copy_nonoverlapping(data, state.output_bytes.as_mut_ptr(), len) };
    0
}

#[cfg(feature = "custom-objects")]
fn object_list_contains(buf: &[u8], len: usize, target: u16) -> bool {
    if len < 2 {
        return false;
    }
    let Some(&lo) = buf.first() else {
        return false;
    };
    let Some(&hi) = buf.get(1) else {
        return false;
    };
    let count = usize::from(u16::from_le_bytes([lo, hi]));
    if len != 2 + count * 2 {
        return false;
    }
    for i in 0..count {
        let off = 2 + i * 2;
        if let (Some(&c_lo), Some(&c_hi)) = (buf.get(off), buf.get(off + 1))
            && u16::from_le_bytes([c_lo, c_hi]) == target
        {
            return true;
        }
    }
    false
}

#[cfg(feature = "custom-objects")]
fn verify_custom_class_validation(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    // SAFETY: Null hooks pointer must return DN_INVALID.
    let rc = unsafe { dn_device_set_custom_classes(s, ptr::null()) };
    assert_eq!(rc, DN_INVALID, "null custom hooks -> DN_INVALID");

    let bad_zero_with_cb = DnCustomClassHooks {
        ctx: (&raw mut *ctx).cast(),
        dispatch: Some(custom_dispatch_cb),
        class_ids: ptr::null(),
        class_count: 0,
    };
    // SAFETY: Stack-owned struct and live storage.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const bad_zero_with_cb) };
    assert_eq!(
        rc, DN_INVALID,
        "class_count == 0 with non-null dispatch -> DN_INVALID"
    );

    for forbidden in [
        0u16, 1, 2, 3, 4, 5, 0x2B, 0x30, 0x63, 0xC8, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0x2FF,
        0x500, 0xFFFF,
    ] {
        let bad = DnCustomClassHooks {
            ctx: (&raw mut *ctx).cast(),
            dispatch: Some(custom_dispatch_cb),
            class_ids: &raw const forbidden,
            class_count: 1,
        };
        // SAFETY: Stack-owned struct and class ID.
        let rc = unsafe { dn_device_set_custom_classes(s, &raw const bad) };
        assert_eq!(
            rc, DN_INVALID,
            "non-vendor class 0x{forbidden:04x} must be rejected"
        );
    }

    let boundary_classes = [0x64u16, 0xC7, 0x300, 0x4FF];
    let good_bounds = DnCustomClassHooks {
        ctx: (&raw mut *ctx).cast(),
        dispatch: Some(custom_dispatch_cb),
        class_ids: boundary_classes.as_ptr(),
        class_count: boundary_classes.len(),
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const good_bounds) };
    assert_eq!(
        rc, DN_OK,
        "vendor class range boundaries 0x64, 0xC7, 0x300, 0x4FF must be accepted"
    );

    let dup_classes = [0x64u16, 0x64u16];
    let bad_dup = DnCustomClassHooks {
        ctx: (&raw mut *ctx).cast(),
        dispatch: Some(custom_dispatch_cb),
        class_ids: dup_classes.as_ptr(),
        class_count: dup_classes.len(),
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const bad_dup) };
    assert_eq!(rc, DN_INVALID, "duplicate custom classes must be rejected");
}

#[cfg(feature = "custom-objects")]
fn verify_custom_attr_overlap_and_callbacks(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    let overlap_pairs = [
        [
            DnCustomAttrSpec {
                class_id: 0x31,
                instance_id: 0,
                attr_id: 110,
                access: DN_ATTR_ACCESS_RW,
            },
            DnCustomAttrSpec {
                class_id: 0x31,
                instance_id: 1,
                attr_id: 110,
                access: DN_ATTR_ACCESS_RW,
            },
        ],
        [
            DnCustomAttrSpec {
                class_id: 0x31,
                instance_id: 2,
                attr_id: 110,
                access: DN_ATTR_ACCESS_RO,
            },
            DnCustomAttrSpec {
                class_id: 0x31,
                instance_id: 0,
                attr_id: 110,
                access: DN_ATTR_ACCESS_RO,
            },
        ],
        [
            DnCustomAttrSpec {
                class_id: 0x01,
                instance_id: 1,
                attr_id: 100,
                access: DN_ATTR_ACCESS_RO,
            },
            DnCustomAttrSpec {
                class_id: 0x01,
                instance_id: 1,
                attr_id: 100,
                access: DN_ATTR_ACCESS_RO,
            },
        ],
    ];
    for pair in overlap_pairs {
        let bad = DnCustomAttrHooks {
            ctx: (&raw mut *ctx).cast(),
            attrs: pair.as_ptr(),
            attr_count: pair.len(),
            read_attr: Some(custom_attr_read_cb),
            write_attr: Some(custom_attr_write_cb),
        };
        // SAFETY: Stack-owned struct and array.
        let rc = unsafe { dn_device_set_custom_attributes(s, &raw const bad) };
        assert_eq!(
            rc, DN_INVALID,
            "overlapping custom attr rules {pair:?} must return DN_INVALID"
        );
    }

    let rw_spec = DnCustomAttrSpec {
        class_id: 0x01,
        instance_id: 1,
        attr_id: 101,
        access: DN_ATTR_ACCESS_RW,
    };
    let bad_no_write = DnCustomAttrHooks {
        ctx: (&raw mut *ctx).cast(),
        attrs: &raw const rw_spec,
        attr_count: 1,
        read_attr: Some(custom_attr_read_cb),
        write_attr: None,
    };
    // SAFETY: Stack-owned struct and spec.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const bad_no_write) };
    assert_eq!(
        rc, DN_INVALID,
        "RW custom attr without write_attr -> DN_INVALID"
    );

    let bad_no_read = DnCustomAttrHooks {
        read_attr: None,
        write_attr: Some(custom_attr_write_cb),
        ..bad_no_write
    };
    // SAFETY: Stack-owned struct and spec.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const bad_no_read) };
    assert_eq!(
        rc, DN_INVALID,
        "custom attr without read_attr -> DN_INVALID"
    );
}

#[cfg(feature = "custom-objects")]
fn verify_custom_attr_validation(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    // SAFETY: Null hooks pointer must return DN_INVALID.
    let rc = unsafe { dn_device_set_custom_attributes(s, ptr::null()) };
    assert_eq!(rc, DN_INVALID, "null custom attr hooks -> DN_INVALID");

    let bad_zero_with_cb = DnCustomAttrHooks {
        ctx: (&raw mut *ctx).cast(),
        read_attr: Some(custom_attr_read_cb),
        ..DnCustomAttrHooks::default()
    };
    // SAFETY: Stack-owned struct and live storage.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const bad_zero_with_cb) };
    assert_eq!(
        rc, DN_INVALID,
        "attr_count == 0 with non-null callback -> DN_INVALID"
    );

    let invalid_singles = [
        DnCustomAttrSpec {
            class_id: 0,
            instance_id: 1,
            attr_id: 100,
            access: DN_ATTR_ACCESS_RO,
        },
        DnCustomAttrSpec {
            class_id: 0x01,
            instance_id: 1,
            attr_id: 99,
            access: DN_ATTR_ACCESS_RO,
        },
        DnCustomAttrSpec {
            class_id: 0x31,
            instance_id: 0,
            attr_id: 6,
            access: DN_ATTR_ACCESS_RW,
        },
        DnCustomAttrSpec {
            class_id: 0x01,
            instance_id: 1,
            attr_id: 100,
            access: 2,
        },
    ];
    for spec in invalid_singles {
        let bad = DnCustomAttrHooks {
            ctx: (&raw mut *ctx).cast(),
            attrs: &raw const spec,
            attr_count: 1,
            read_attr: Some(custom_attr_read_cb),
            write_attr: Some(custom_attr_write_cb),
        };
        // SAFETY: Stack-owned struct and spec.
        let rc = unsafe { dn_device_set_custom_attributes(s, &raw const bad) };
        assert_eq!(
            rc, DN_INVALID,
            "invalid custom attr spec {spec:?} must return DN_INVALID"
        );
    }

    verify_custom_attr_overlap_and_callbacks(s, ctx);
}

#[cfg(all(feature = "group2-only", feature = "custom-objects"))]
fn verify_wire_custom_additional_status(s: *mut DnDeviceStorage) {
    let alloc = DnCanFrame {
        id: 0x400 | (6 << 3) | 6,
        len: 6,
        data: [1, 0x4B, 3, 1, 0x03, 1, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from stack-owned `alloc`.
    let rc = unsafe { dn_device_on_frame(s, &raw const alloc) };
    assert_eq!(rc, DN_OK, "allocate explicit+poll");

    let mut rsp = DnCanFrame::default();
    let mut tok = 0u32;
    // SAFETY: `s` is live and disjoint from stack locals.
    let rc = unsafe { dn_device_pending_tx(s, &raw mut rsp, &raw mut tok) };
    assert_eq!(rc, DN_OK, "alloc reply");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, tok, 1) };
    assert_eq!(rc, DN_OK, "tx done");

    // Send Explicit GET 0x64/9/1 -> expects Error Response [1, 0x94, 0x16, 0x42].
    let bad_inst = DnCanFrame {
        id: 0x400 | (6 << 3) | 4,
        len: 5,
        data: [1, 0x0E, 0x64, 9, 1, 0, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from `bad_inst`.
    let rc = unsafe { dn_device_on_frame(s, &raw const bad_inst) };
    assert_eq!(rc, DN_OK, "custom error request");
    // SAFETY: `s` is live and disjoint from stack locals.
    let rc = unsafe { dn_device_pending_tx(s, &raw mut rsp, &raw mut tok) };
    assert_eq!(rc, DN_OK, "custom error reply");
    assert_eq!(
        (rsp.len, rsp.data[0], rsp.data[1], rsp.data[2], rsp.data[3]),
        (4, 1, 0x94, 0x16, 0x42),
        "wire error must carry both general status 0x16 and additional status 0x42"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, tok, 1) };
    assert_eq!(rc, DN_OK, "tx done");
}

#[cfg(feature = "custom-objects")]
fn verify_generic_assembly_dispatch(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    let mut buf = [0u8; 64];
    // Vol. 1 Ed. 3.37 Tables 4-4.2, 5A-5.3. Count and maximum differ.
    for (attr, expected) in [(1, 3), (2, 101), (3, 2)] {
        // SAFETY: `s` is live.
        let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 4, 0, attr), &[], &mut buf) };
        assert_eq!(
            (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
            (DN_OK, 2, expected),
            "Assembly class attribute {attr}"
        );
    }
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 4, 100, 3), &[], &mut buf) };
    assert_eq!((rc, len), (DN_OK, 4), "Assembly 100 Data GET");
    assert_eq!(
        buf.get(..4),
        Some([0x11, 0x22, 0x33, 0x44].as_slice()),
        "Assembly 100 bytes"
    );
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 4, 101, 4), &[], &mut buf) };
    assert_eq!(
        (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
        (DN_OK, 2, 2),
        "Assembly 101 Size = 2"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 4, 101, 3), &[0xCD, 0xEF], &mut []) };
    assert_eq!((rc, ctx.output_bytes), (DN_OK, [0xCD, 0xEF]), "Asm 101 SET");
}

#[cfg(feature = "custom-objects")]
fn verify_custom_object_dispatch(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    let mut buf = [0u8; 64];
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 2, 1, 1), &[], &mut buf) };
    assert_eq!(rc, DN_OK, "0x02/1/1 read must succeed");
    assert!(
        object_list_contains(&buf, len, 0x04)
            && object_list_contains(&buf, len, 0x64)
            && object_list_contains(&buf, len, 0x0300),
        "Object_list must contain 0x04, 0x64, and 0x0300"
    );

    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x64, 1, 1), &[], &mut buf) };
    assert_eq!(
        (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
        (DN_OK, 2, 0x1234),
        "GET 0x64/1/1"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 0x64, 1, 1), &[0x78, 0x56], &mut []) };
    assert_eq!((rc, ctx.reg_u16), (DN_OK, 0x5678), "SET 0x64/1/1");
    let custom_svc = DnRequest {
        class_id: 0x0300,
        instance_id: 1,
        attribute_id: 0,
        service: 0x4B,
        has_attribute: 0,
    };
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, custom_svc, &[], &mut buf) };
    assert_eq!((rc, len, buf[0]), (DN_OK, 1, 0xA5), "0x0300/1 svc 0x4B");
    let calls = ctx.custom_calls;
    let reply = DnRequest {
        service: 0xCB,
        ..custom_svc
    };
    // SAFETY: `s` is live and output storage is separate from the callback context.
    let (rc, _) = unsafe { dispatch_raw(s, reply, &[], &mut buf) };
    assert_eq!(
        (rc, ctx.custom_calls, buf[0]),
        (DN_INVALID, calls, 0xA5),
        "a response must not invoke a request callback or clear its output"
    );
    ctx.return_overflow = true;
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x64, 1, 1), &[], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::ReplyDataTooLarge as u8),
        "out_len > out_cap must return ReplyDataTooLarge"
    );
    ctx.return_overflow = false;
}

#[cfg(feature = "custom-objects")]
fn verify_identity_custom_attr_dispatch(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    let mut buf = [0u8; 64];
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 1, 1, 1), &[], &mut buf) };
    assert_eq!(
        (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
        (DN_OK, 2, 0x1234),
        "standard 0x01/1/1 Vendor ID unaffected"
    );
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 1, 1, 100), &[], &mut buf) };
    assert_eq!(
        (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
        (DN_OK, 2, 0xCAFE),
        "GET 0x01/1/100"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 1, 1, 100), &[0x01], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::TooMuchData as u8),
        "GET custom attr with extra payload -> TooMuchData (0x15)"
    );
    let prev_writes = ctx.attr_writes;
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 1, 1, 100), &[0x01, 0x02], &mut []) };
    assert_eq!(
        (rc, ctx.attr_writes),
        (
            i32::from(CipGeneralStatusAbi::AttributeNotSettable as u8),
            prev_writes
        ),
        "SET RO custom attr must fail with 0x0E before invoking C"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 1, 1, 101), &[0x34, 0x12], &mut []) };
    assert_eq!((rc, ctx.id_attr101), (DN_OK, 0x1234), "SET 0x01/1/101");
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 1, 2, 101), &[], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8),
        "wildcard on 0x01 must not claim nonexistent instance 2"
    );
    ctx.return_overflow = true;
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 1, 1, 100), &[], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::ReplyDataTooLarge as u8),
        "custom attr out_len > out_cap -> ReplyDataTooLarge"
    );
    ctx.return_overflow = false;
}

#[cfg(feature = "custom-objects")]
fn register_and_verify_generic_assemblies(s: *mut DnDeviceStorage, ctx: &mut CustomTestCtx) {
    let bad_asm_specs = [DnAssemblySpec {
        instance_id: 101,
        direction: DN_IO_DIR_OUTPUT,
        byte_len: 2,
    }];
    let bad_asm_no_write = DnAssemblyHooks {
        ctx: (&raw mut *ctx).cast(),
        assemblies: bad_asm_specs.as_ptr(),
        assembly_count: 1,
        read_assembly: Some(generic_asm_read),
        write_assembly: None,
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const bad_asm_no_write) };
    assert_eq!(
        rc, DN_INVALID,
        "output assembly without write callback -> DN_INVALID"
    );

    // CIP Vol. 1 Ed. 3.37 Table 5A-5.2. The C registration interface defines
    // static data, not predefined diagnostic or heartbeat connection points.
    for (instance_id, expected) in [
        (0, DN_INVALID),
        (1, DN_OK),
        (209, DN_OK),
        (210, DN_INVALID),
        (215, DN_INVALID),
        (216, DN_INVALID),
        (236, DN_INVALID),
        (237, DN_INVALID),
        (239, DN_INVALID),
        (240, DN_OK),
        (u16::MAX, DN_OK),
    ] {
        let spec = DnAssemblySpec {
            instance_id,
            direction: DN_IO_DIR_INPUT,
            byte_len: 4,
        };
        let hooks = DnAssemblyHooks {
            assemblies: &raw const spec,
            ..bad_asm_no_write
        };
        // SAFETY: Stack-owned spec and hooks are valid and disjoint from s.
        let rc = unsafe { dn_device_set_assemblies(s, &raw const hooks) };
        assert_eq!(rc, expected, "generic static assembly {instance_id}");
    }

    let asm_specs = [
        DnAssemblySpec {
            instance_id: 100,
            direction: DN_IO_DIR_INPUT,
            byte_len: 4,
        },
        DnAssemblySpec {
            instance_id: 101,
            direction: DN_IO_DIR_OUTPUT,
            byte_len: 2,
        },
    ];
    let asm_hooks = DnAssemblyHooks {
        ctx: (&raw mut *ctx).cast(),
        assemblies: asm_specs.as_ptr(),
        assembly_count: asm_specs.len(),
        read_assembly: Some(generic_asm_read),
        write_assembly: Some(generic_asm_write),
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const asm_hooks) };
    assert_eq!(rc, DN_OK, "generic assemblies must register");

    verify_custom_object_dispatch(s, ctx);
    verify_generic_assembly_dispatch(s, ctx);

    #[cfg(feature = "poll")]
    {
        // SAFETY: `s` is live.
        let rc =
            unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 100, 101) };
        assert_eq!(
            rc,
            expected_transport_status(),
            "generic device Poll selection"
        );
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_assemblies(s, &raw const asm_hooks) };
        assert_eq!(
            rc,
            if HAS_TRANSPORT { DN_STATE } else { DN_OK },
            "only a successful Poll binding locks the generic assembly table"
        );
    }
}

#[cfg(feature = "custom-objects")]
#[test]
fn generic_device_custom_classes_attrs_and_assemblies_validation_and_dispatch() {
    let mut storage = zero_storage();
    let cfg = base_config(6, 0);
    let mut ctx = CustomTestCtx {
        reg_u16: 0x1234,
        input_bytes: [0x11, 0x22, 0x33, 0x44],
        output_bytes: [0xAA, 0xBB],
        id_attr100: 0xCAFE,
        id_attr101: 0x1020,
        ..CustomTestCtx::default()
    };
    let s = &raw mut storage;

    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "generic device init must succeed");

    verify_custom_class_validation(s, &mut ctx);
    verify_custom_attr_validation(s, &mut ctx);

    let custom_classes = [0x64u16, 0x0300u16];
    let custom_hooks = DnCustomClassHooks {
        ctx: (&raw mut ctx).cast(),
        dispatch: Some(custom_dispatch_cb),
        class_ids: custom_classes.as_ptr(),
        class_count: custom_classes.len(),
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const custom_hooks) };
    assert_eq!(rc, DN_OK, "valid custom classes must register");

    let custom_attrs = [
        DnCustomAttrSpec {
            class_id: 0x01,
            instance_id: 1,
            attr_id: 100,
            access: DN_ATTR_ACCESS_RO,
        },
        DnCustomAttrSpec {
            class_id: 0x01,
            instance_id: 0,
            attr_id: 101,
            access: DN_ATTR_ACCESS_RW,
        },
    ];
    let attr_hooks = DnCustomAttrHooks {
        ctx: (&raw mut ctx).cast(),
        attrs: custom_attrs.as_ptr(),
        attr_count: custom_attrs.len(),
        read_attr: Some(custom_attr_read_cb),
        write_attr: Some(custom_attr_write_cb),
    };
    // SAFETY: Stack-owned struct and array.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
    assert_eq!(rc, DN_OK, "valid custom attributes must register");

    verify_identity_custom_attr_dispatch(s, &mut ctx);
    register_and_verify_generic_assemblies(s, &mut ctx);

    #[cfg(any(feature = "group2-only", feature = "ucmm"))]
    {
        // SAFETY: `s` is live.
        unsafe { bring_online(s) };
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_custom_classes(s, &raw const custom_hooks) };
        assert_eq!(rc, DN_STATE, "set_custom_classes while Online -> DN_STATE");
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
        assert_eq!(
            rc, DN_STATE,
            "set_custom_attributes while Online -> DN_STATE"
        );
        let empty_asm = DnAssemblyHooks::default();
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_assemblies(s, &raw const empty_asm) };
        assert_eq!(rc, DN_STATE, "set_assemblies while Online -> DN_STATE");
    }

    #[cfg(feature = "group2-only")]
    verify_wire_custom_additional_status(s);

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(feature = "custom-objects", feature = "group2-only"))]
#[test]
fn wildcard_connection_custom_attr_rejects_nonexistent_instances() {
    let mut storage = zero_storage();
    let cfg = DnDeviceConfig {
        mode: DN_MODE_GROUP2_ONLY,
        ..base_config(6, 0)
    };
    let mut ctx = CustomTestCtx::default();
    let s = &raw mut storage;

    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "Group2Only init must succeed");

    let spec = DnCustomAttrSpec {
        class_id: 0x05,
        instance_id: 0,
        attr_id: 100,
        access: DN_ATTR_ACCESS_RO,
    };
    let hooks = DnCustomAttrHooks {
        ctx: (&raw mut ctx).cast(),
        attrs: &raw const spec,
        attr_count: 1,
        read_attr: Some(custom_attr_read_cb),
        write_attr: None,
    };
    // SAFETY: Stack-owned hooks and spec are valid.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const hooks) };
    assert_eq!(rc, DN_OK, "wildcard 0x05 custom attr must register");

    let mut buf = [0u8; 8];
    let not_exist = i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8);
    for inst in [1u16, 6, 99] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x05, inst, 100), &[], &mut buf) };
        assert_eq!(
            (rc, ctx.attr_reads),
            (not_exist, 0),
            "unallocated/nonexistent 0x05/{inst}/100 must return 0x16 without invoking C"
        );
    }

    // Bring Online and allocate Explicit connection (instance 1).
    // SAFETY: `s` is live.
    unsafe { bring_online(s) };
    let alloc = DnCanFrame {
        id: 0x400 | (6 << 3) | 6,
        len: 6,
        data: [1, 0x4B, 3, 1, 0x01, 1, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from `alloc`.
    let rc = unsafe { dn_device_on_frame(s, &raw const alloc) };
    assert_eq!(rc, DN_OK, "allocate explicit");
    let mut rsp = DnCanFrame::default();
    let mut tok = 0u32;
    // SAFETY: `s` is live and disjoint from locals.
    let rc = unsafe { dn_device_pending_tx(s, &raw mut rsp, &raw mut tok) };
    assert_eq!(rc, DN_OK, "alloc reply");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, tok, 1) };
    assert_eq!(rc, DN_OK, "tx ok");

    // Allocated instance 1 must now dispatch to C; unallocated/invalid instances must stay 0x16.
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x05, 1, 100), &[], &mut buf) };
    assert_eq!(
        (
            rc,
            len,
            u16::from_le_bytes([buf[0], buf[1]]),
            ctx.attr_reads
        ),
        (DN_OK, 2, 0x0501, 1),
        "allocated 0x05/1/100 must invoke C callback"
    );
    for inst in [2u16, 6, 99] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x05, inst, 100), &[], &mut buf) };
        assert_eq!(
            (rc, ctx.attr_reads),
            (not_exist, 1),
            "0x05/{inst}/100 in Group2Only must return 0x16 without invoking C"
        );
    }

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(feature = "emfc", feature = "custom-objects"))]
#[test]
fn emfc_allows_vendor_class_custom_attrs_and_blocks_semiconductor_collisions() {
    let mut storage = zero_storage();
    let cfg = base_config(7, 0);
    let mut ctx = CustomTestCtx {
        reg_u16: 0xBEEF,
        sensor_fs: [100, 200, 300],
        ..CustomTestCtx::default()
    };
    let emfc_hooks = emfc::DnEmfcHooks {
        ctx: (&raw mut ctx).cast(),
        capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT & !profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(noop_emfc_int),
        apply_int_outputs: Some(noop_apply_int),
        ..emfc::DnEmfcHooks::default()
    };
    let s = &raw mut storage;
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const emfc_hooks,
        )
    };
    assert_eq!(rc, DN_OK, "EMFC init");

    // Empty DnAssemblyHooks cleanly clears vendor assemblies on EMFC before Online.
    let empty_asm = DnAssemblyHooks::default();
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const empty_asm) };
    assert_eq!(rc, DN_OK, "clearing vendor assemblies on EMFC -> DN_OK");

    for semi_cls in 0x30u16..=0x34 {
        let bad = DnCustomClassHooks {
            ctx: (&raw mut ctx).cast(),
            dispatch: Some(custom_dispatch_cb),
            class_ids: &raw const semi_cls,
            class_count: 1,
        };
        // SAFETY: `s` is live.
        let rc = unsafe { dn_device_set_custom_classes(s, &raw const bad) };
        assert_eq!(
            rc, DN_INVALID,
            "EMFC must reject custom class 0x{semi_cls:02x}"
        );
    }

    let cls_65 = 0x65u16;
    let good = DnCustomClassHooks {
        ctx: (&raw mut ctx).cast(),
        dispatch: Some(custom_dispatch_cb),
        class_ids: &raw const cls_65,
        class_count: 1,
    };
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const good) };
    assert_eq!(rc, DN_OK, "EMFC must accept custom class 0x65");

    // Register wildcard custom attribute on S-Analog Sensor 0x31 attr 110 (all 3 sensors).
    let sensor_attr = DnCustomAttrSpec {
        class_id: 0x31,
        instance_id: 0,
        attr_id: 110,
        access: DN_ATTR_ACCESS_RW,
    };
    let attr_hooks = DnCustomAttrHooks {
        ctx: (&raw mut ctx).cast(),
        attrs: &raw const sensor_attr,
        attr_count: 1,
        read_attr: Some(custom_attr_read_cb),
        write_attr: Some(custom_attr_write_cb),
    };
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
    assert_eq!(rc, DN_OK, "EMFC must accept custom attribute 0x31/*/110");

    let mut buf = [0u8; 64];
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 2, 1, 1), &[], &mut buf) };
    assert_eq!(rc, DN_OK, "EMFC 0x02/1/1");
    assert!(
        object_list_contains(&buf, len, 0x30) && object_list_contains(&buf, len, 0x65),
        "EMFC Object_list must contain both 0x30 and 0x65"
    );
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x65, 1, 1), &[], &mut buf) };
    assert_eq!(
        (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
        (DN_OK, 2, 0xBEEF),
        "EMFC custom class 0x65 GET"
    );

    // Wildcard 0x31/*/110 accesses sensors 1..=3, rejects sensor 4 (0x16) and class-0 (0x14).
    for (inst, expected) in [(1u16, 100u16), (2, 200), (3, 300)] {
        // SAFETY: `s` is live.
        let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x31, inst, 110), &[], &mut buf) };
        assert_eq!(
            (rc, len, u16::from_le_bytes([buf[0], buf[1]])),
            (DN_OK, 2, expected),
            "GET 0x31/{inst}/110"
        );
    }
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x10, 0x31, 2, 110), &[0xE8, 0x03], &mut []) };
    assert_eq!((rc, ctx.sensor_fs[1]), (DN_OK, 1000), "SET 0x31/2/110");
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x31, 4, 110), &[], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8),
        "0x31/4/110 must return ObjectDoesNotExist (0x16)"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0E, 0x31, 0, 110), &[], &mut buf) };
    assert_eq!(
        rc,
        i32::from(CipGeneralStatusAbi::AttributeNotSupported as u8),
        "0x31/0/110 must return AttributeNotSupported (0x14)"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(feature = "diagnostics")]
#[test]
fn diagnostics_api_tracks_counters_across_reset_and_clears_on_reset_diagnostics() {
    assert_eq!(
        mem::size_of::<DnDeviceDiagnostics>(),
        40,
        "DnDeviceDiagnostics must be 10 packed u32 fields (40 bytes)"
    );
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let mut diag = DnDeviceDiagnostics::default();

    // SAFETY: Inactive storage must return DN_STATE.
    let rc = unsafe { dn_device_diagnostics(s, &raw mut diag) };
    assert_eq!(rc, DN_STATE, "diagnostics on inactive storage -> DN_STATE");
    // SAFETY: Inactive storage must return DN_STATE.
    let rc = unsafe { dn_device_reset_diagnostics(s) };
    assert_eq!(
        rc, DN_STATE,
        "reset_diagnostics on inactive storage -> DN_STATE"
    );

    let cfg = base_config(4, 0);
    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "init");

    // SAFETY: Null output pointer must return DN_INVALID.
    let rc = unsafe { dn_device_diagnostics(s, ptr::null_mut()) };
    assert_eq!(rc, DN_INVALID, "null diag out -> DN_INVALID");

    // Frame while Checking -> increments rx_frames & silent_drop_inactive_state.
    let early = DnCanFrame {
        id: 0x400 | (4 << 3) | 6,
        len: 6,
        data: [1, 0x4B, 3, 1, 1, 1, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from `early`.
    let rc = unsafe { dn_device_on_frame(s, &raw const early) };
    assert_eq!(rc, DN_OK, "early frame silently dropped");

    // SAFETY: `s` is live.
    unsafe { bring_online(s) };

    // Invalid service (> 0x7F) on unconnected request -> increments silent_drop_invalid_service.
    #[cfg(feature = "group2-only")]
    {
        let bad_svc = DnCanFrame {
            id: 0x400 | (4 << 3) | 6,
            len: 5,
            data: [1, 0x8E, 1, 1, 1, 0, 0, 0],
        };
        // SAFETY: `s` is live and disjoint from `bad_svc`.
        let rc = unsafe { dn_device_on_frame(s, &raw const bad_svc) };
        assert_eq!(rc, DN_OK, "service > 0x7F silently dropped");
    }

    // Bus-off persists in diagnostics across dn_device_reset.
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_bus_off(s) };
    assert_eq!(rc, DN_OK, "bus_off");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, 0) };
    assert_eq!(rc, DN_OK, "reset");

    // SAFETY: `s` is live and disjoint from `diag`.
    let rc = unsafe { dn_device_diagnostics(s, &raw mut diag) };
    assert_eq!(rc, DN_OK, "diagnostics query");
    assert_eq!(
        diag.silent_drop_inactive_state, 1,
        "early frame must count as inactive drop"
    );
    assert_eq!(diag.bus_off_events, 1, "bus_off_events survives reset");
    assert!(diag.tx_frames >= 2, "DupMAC probes counted in tx_frames");
    #[cfg(feature = "group2-only")]
    assert_eq!(
        diag.silent_drop_invalid_service, 1,
        "service > 0x7F counted as silent_drop_invalid_service"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset_diagnostics(s) };
    assert_eq!(rc, DN_OK, "reset_diagnostics");
    // SAFETY: `s` is live and disjoint from `diag`.
    let rc = unsafe { dn_device_diagnostics(s, &raw mut diag) };
    assert_eq!(rc, DN_OK, "diagnostics after reset_diagnostics");
    assert_eq!(
        diag,
        DnDeviceDiagnostics::default(),
        "reset_diagnostics must zero every counter"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(any(feature = "mfc", feature = "emfc"))]
#[test]
fn standard_value_debug_and_constructors_are_sound() {
    extern crate std;
    use cip_semiconductor_objects::{StandardValue, protocol::limits};

    // Safe Rust callers can construct mismatched `(kind, len)` with uninit union bytes;
    // `Debug::fmt` must never touch `data` or call `assume_init`.
    let untrusted = profiles::DnStandardValue {
        kind: profiles::DN_STANDARD_TEXT,
        len: 255,
        data: profiles::DnStandardPayload {
            bytes: [mem::MaybeUninit::uninit(); 64],
        },
    };
    let dbg = std::format!("{untrusted:?}");
    assert!(
        dbg.contains("DnStandardValue") && dbg.contains("kind: 8") && dbg.contains("len: 255"),
        "safe Debug must format kind/len safely: {dbg}"
    );

    // Safe constructors zero all 64 payload bytes and canonicalize -0.0f32 -> +0.0f32.
    let v_bool = profiles::DnStandardValue::new_bool(true);
    let v_date = profiles::DnStandardValue::new_date(1234);
    let v_neg_zero = profiles::DnStandardValue::new_real(-0.0f32).expect("-0.0 is finite");
    let v_fs = profiles::DnStandardValue::new_gas_full_scale(-0.0f32, 0x1401).expect("-0.0 fs");
    let v_text = profiles::DnStandardValue::new_text("N2").expect("short text fits");
    let v_bytes = profiles::DnStandardValue::new_bytes(&[1, 2, 3]).expect("bytes fit");
    assert_eq!(v_bool.kind, profiles::DN_STANDARD_BOOL);
    assert_eq!(v_date.kind, profiles::DN_STANDARD_UINT);
    // SAFETY: `v_text` was constructed via `new_text` which zero-initializes all 64 bytes.
    let text_bytes = unsafe { &v_text.data.bytes };
    // SAFETY: `new_text` initialized all 64 bytes of `v_text.data.bytes`.
    let text_tail = unsafe { text_bytes[2].assume_init() };
    assert_eq!(text_tail, 0, "new_text must zero-pad unused tail bytes");
    // SAFETY: `v_bytes` was constructed via `new_bytes` which zero-initializes all 64 bytes.
    let raw_bytes = unsafe { &v_bytes.data.bytes };
    // SAFETY: `new_bytes` initialized all 64 bytes of `v_bytes.data.bytes`.
    let bytes_tail = unsafe { raw_bytes[3].assume_init() };
    assert_eq!(bytes_tail, 0, "new_bytes must zero-pad unused tail bytes");
    assert!(
        profiles::DnStandardValue::new_real(f32::NAN).is_err(),
        "new_real must reject NaN"
    );
    assert!(
        profiles::DnStandardValue::new_gas_full_scale(f32::INFINITY, 0x1401).is_err(),
        "new_gas_full_scale must reject Infinity"
    );
    assert!(
        profiles::DnStandardValue::new_text(&"x".repeat(65)).is_err(),
        "new_text must reject > 64 bytes"
    );
    assert!(
        profiles::DnStandardValue::new_bytes(&[0u8; 65]).is_err(),
        "new_bytes must reject > 64 bytes"
    );

    // SAFETY: `v_neg_zero` was initialized via `new_real`.
    let decoded_neg_zero = unsafe { profiles::DnStandardValue::decode_ptr(&raw const v_neg_zero) }
        .expect("decode -0.0");
    assert_eq!(
        decoded_neg_zero,
        StandardValue::Real(0.0f32),
        "decoded -0.0 must be canonical +0.0"
    );
    if let StandardValue::Real(f) = decoded_neg_zero {
        assert_eq!(f.to_bits(), 0.0f32.to_bits(), "sign bit must be cleared");
    }

    // SAFETY: `v_fs` was initialized via `new_gas_full_scale`.
    let decoded_fs = unsafe { profiles::DnStandardValue::decode_ptr(&raw const v_fs) }
        .expect("decode -0.0 GasFullScale");
    if let StandardValue::GasFullScale(fs) = decoded_fs {
        assert_eq!(
            fs.amount.to_bits(),
            0.0f32.to_bits(),
            "GasFullScale -0.0 sign bit must be cleared"
        );
        assert_eq!(fs.units, limits::GAS_FULL_SCALE_DEFAULT_UNITS);
    } else {
        panic!("expected GasFullScale");
    }
}

#[cfg(any(feature = "mfc", feature = "emfc"))]
#[test]
fn standard_value_decode_ptr_handles_uninit_tail_and_padding() {
    use cip_semiconductor_objects::StandardValue;

    // Simulate C callback leaving tail bytes (`bytes[len..64]`) AND `DnGasFullScale` 2-byte
    // struct tail padding completely uninitialized (`MaybeUninit::uninit()`).
    let mut c_text = mem::MaybeUninit::<profiles::DnStandardValue>::uninit();
    let ptr = c_text.as_mut_ptr();
    // SAFETY: `ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let kind_ptr = unsafe { &raw mut (*ptr).kind };
    // SAFETY: Writing `kind`.
    unsafe { kind_ptr.write(profiles::DN_STANDARD_TEXT) };
    // SAFETY: `ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let len_ptr = unsafe { &raw mut (*ptr).len };
    // SAFETY: Writing `len = 2`.
    unsafe { len_ptr.write(2) };
    let data_base = c_text.as_mut_ptr().cast::<u8>();
    let payload_offset = mem::offset_of!(profiles::DnStandardValue, data);
    // SAFETY: Offset 0 of `data` is writable inside `c_text` while leaving `bytes[2..64]` uninit.
    let dst0 = unsafe { data_base.add(payload_offset) };
    // SAFETY: Offset 1 of `data` is writable inside `c_text`.
    let dst1 = unsafe { data_base.add(payload_offset + 1) };
    // SAFETY: Writing `bytes[0] = b'N'`.
    unsafe { dst0.write(b'N') };
    // SAFETY: Writing `bytes[1] = b'2'`.
    unsafe { dst1.write(b'2') };
    // SAFETY: `kind`, `len = 2`, and `bytes[0..2]` are initialized.
    let decoded_c_text = unsafe { profiles::DnStandardValue::decode_ptr(c_text.as_ptr()) }
        .expect("C callback text with uninit tail must decode");
    assert_eq!(
        decoded_c_text,
        StandardValue::ShortString(
            cip_semiconductor_objects::ShortText::try_new("N2").expect("N2")
        )
    );

    // Invalid `len > 64` from C must return Err without reading past the union.
    // SAFETY: Updating `len = 65` on `c_text`.
    unsafe { len_ptr.write(65) };
    // SAFETY: `kind` and `len = 65` are initialized; `decode_ptr` rejects before reading `bytes`.
    let bad_len = unsafe { profiles::DnStandardValue::decode_ptr(c_text.as_ptr()) };
    assert_eq!(bad_len, Err(CipError::InvalidAttributeValue));

    // Simulate C callback writing `dn_gas_full_scale_t` fields individually with uninit tail padding.
    let mut c_fs = mem::MaybeUninit::<profiles::DnStandardValue>::uninit();
    let fs_ptr = c_fs.as_mut_ptr();
    // SAFETY: `fs_ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let fs_kind_ptr = unsafe { &raw mut (*fs_ptr).kind };
    // SAFETY: Writing `kind`.
    unsafe { fs_kind_ptr.write(profiles::DN_STANDARD_GAS_FULL_SCALE) };
    // SAFETY: `fs_ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let fs_data_ptr = unsafe { &raw mut (*fs_ptr).data }.cast::<profiles::DnGasFullScale>();
    // SAFETY: `fs_data_ptr` points to `gas_full_scale` inside `c_fs`.
    let amount_ptr = unsafe { &raw mut (*fs_data_ptr).amount };
    // SAFETY: Writing `amount` without touching 2-byte struct tail padding.
    unsafe { amount_ptr.write(-0.0f32) };
    // SAFETY: `fs_data_ptr` points to `gas_full_scale`.
    let units_ptr = unsafe { &raw mut (*fs_data_ptr).units };
    // SAFETY: Writing `units` without touching 2-byte struct tail padding.
    unsafe { units_ptr.write(0x1401) };
    // SAFETY: `kind`, `amount`, and `units` are initialized; tail padding stays uninitialized.
    let decoded_c_fs = unsafe { profiles::DnStandardValue::decode_ptr(c_fs.as_ptr()) }
        .expect("C GasFullScale with uninit tail padding must decode");
    if let StandardValue::GasFullScale(fs) = decoded_c_fs {
        assert_eq!(fs.amount.to_bits(), 0.0f32.to_bits());
        assert_eq!(fs.units, 0x1401);
    } else {
        panic!("expected GasFullScale");
    }

    // Numeric / struct variants also succeed when `len` is uninitialized or garbage (`0xAA`),
    // matching `bd_h06_firmware`'s `obj_set_numeric_value` C pattern.
    let mut c_real = mem::MaybeUninit::<profiles::DnStandardValue>::uninit();
    let real_ptr = c_real.as_mut_ptr();
    // SAFETY: `real_ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let real_kind_ptr = unsafe { &raw mut (*real_ptr).kind };
    // SAFETY: Writing `kind = DN_STANDARD_REAL`.
    unsafe { real_kind_ptr.write(profiles::DN_STANDARD_REAL) };
    // SAFETY: `real_ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let real_len_ptr = unsafe { &raw mut (*real_ptr).len };
    // SAFETY: Explicitly poison `len = 0xAA` (garbage/stale value ignored for scalars).
    unsafe { real_len_ptr.write(0xAA) };
    // SAFETY: `real_ptr` points to stack-owned `MaybeUninit<DnStandardValue>`.
    let real_val_ptr = unsafe { &raw mut (*real_ptr).data }.cast::<f32>();
    // SAFETY: Writing `real_val = 42.5` while leaving `bytes[4..64]` uninitialized.
    unsafe { real_val_ptr.write(42.5f32) };
    // SAFETY: `kind` and `real_val` are initialized; `len` (0xAA) and tail bytes are ignored.
    let decoded_c_real = unsafe { profiles::DnStandardValue::decode_ptr(c_real.as_ptr()) }
        .expect("C REAL with garbage len and uninit tail must decode");
    assert_eq!(decoded_c_real, StandardValue::Real(42.5));
}

#[test]
fn c_storage_passes_null_for_zero_length_slices() {
    use devicenet_device::NonvolatileStore;

    struct NullCheckCtx {
        load_saw_null: bool,
        save_saw_null: bool,
    }

    unsafe extern "C" fn check_load(
        ctx: *mut c_void,
        _key: persistent::DnNvKey,
        dest: *mut u8,
        capacity: usize,
        written: *mut usize,
    ) -> persistent::DnNvStatus {
        // SAFETY: Test binds `ctx` to `NullCheckCtx` and `written` to a local `usize`.
        let state = unsafe { &mut *ctx.cast::<NullCheckCtx>() };
        assert_eq!(capacity, 0);
        state.load_saw_null = dest.is_null();
        // SAFETY: `written` is valid.
        unsafe { written.write(0) };
        persistent::DN_NV_OK
    }

    unsafe extern "C" fn check_save(
        ctx: *mut c_void,
        _key: persistent::DnNvKey,
        data: *const u8,
        len: usize,
    ) -> persistent::DnNvStatus {
        // SAFETY: Test binds `ctx` to `NullCheckCtx`.
        let state = unsafe { &mut *ctx.cast::<NullCheckCtx>() };
        assert_eq!(len, 0);
        state.save_saw_null = data.is_null();
        persistent::DN_NV_OK
    }

    let mut ctx = NullCheckCtx {
        load_saw_null: false,
        save_saw_null: false,
    };
    let mut store = persistent::CStorage {
        ctx: (&raw mut ctx).cast(),
        load: check_load,
        save: check_save,
        clear_all: None,
    };
    let path = ObjectPath::attribute(3, 1, 1);
    assert_eq!(store.load(path, &mut []), Ok(Some(0)));
    assert_eq!(store.save(path, &[]), Ok(()));
    assert!(
        ctx.load_saw_null,
        "CStorage::load must pass NULL (not 0x1) for 0-len slice"
    );
    assert!(
        ctx.save_saw_null,
        "CStorage::save must pass NULL (not 0x1) for 0-len slice"
    );
}

#[cfg(all(feature = "custom-objects", any(feature = "mfc", feature = "emfc")))]
#[test]
fn vendor_assembly_table_passes_null_for_zero_length_slices() {
    struct AsmNullCtx {
        read_saw_null: bool,
        write_saw_null: bool,
    }

    unsafe extern "C" fn check_read(
        ctx: *mut c_void,
        _inst: u16,
        out: *mut u8,
        cap: usize,
        written: *mut usize,
    ) -> DnCipStatus {
        // SAFETY: Test binds `ctx` to `AsmNullCtx` and `written` to a local `usize`.
        let state = unsafe { &mut *ctx.cast::<AsmNullCtx>() };
        assert_eq!(cap, 0);
        state.read_saw_null = out.is_null();
        // SAFETY: `written` is valid.
        unsafe { written.write(0) };
        0
    }

    unsafe extern "C" fn check_write(
        ctx: *mut c_void,
        _inst: u16,
        data: *const u8,
        len: usize,
    ) -> DnCipStatus {
        // SAFETY: Test binds `ctx` to `AsmNullCtx`.
        let state = unsafe { &mut *ctx.cast::<AsmNullCtx>() };
        assert_eq!(len, 0);
        state.write_saw_null = data.is_null();
        0
    }

    let mut ctx = AsmNullCtx {
        read_saw_null: false,
        write_saw_null: false,
    };
    let spec = [custom::DnAssemblySpec {
        instance_id: 100,
        direction: custom::DN_IO_DIR_OUTPUT,
        byte_len: 1,
    }];
    let raw_hooks = custom::DnAssemblyHooks {
        ctx: (&raw mut ctx).cast(),
        assemblies: spec.as_ptr(),
        assembly_count: 1,
        read_assembly: Some(check_read),
        write_assembly: Some(check_write),
    };
    // SAFETY: `spec` is valid for 1 entry.
    let generic = unsafe { custom::GenericAssemblies::from_raw(raw_hooks) }.expect("valid spec");
    let table = profiles::VendorAssemblyTable::try_from_generic(&generic).expect("vendor table");
    assert_eq!(table.read(100, &mut []), Ok(0));
    assert_eq!(table.write(100, &[]), Ok(()));
    assert!(
        ctx.read_saw_null,
        "VendorAssemblyTable::read must pass NULL (not 0x1) for 0-len slice"
    );
    assert!(
        ctx.write_saw_null,
        "VendorAssemblyTable::write must pass NULL (not 0x1) for 0-len slice"
    );
}

#[cfg(all(feature = "ucmm", not(feature = "group2-only"), feature = "poll"))]
#[test]
fn ucmm_only_build_ignores_group2_msg6_and_accepts_ucmm_open() {
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let cfg = DnDeviceConfig {
        mode: DN_MODE_UCMM,
        ..base_config(6, 0)
    };
    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "UCMM-only init must succeed");
    // SAFETY: `s` is live.
    unsafe { bring_online(s) };

    // Group 2 Only Unconnected Port (Msg 6 = 0x436 for MAC 6): must be silently ignored (no TX).
    let g2_alloc = DnCanFrame {
        id: 0x400 | (6 << 3) | 6,
        len: 6,
        data: [1, 0x4B, 3, 1, 3, 1, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from `g2_alloc`.
    let g2_rc = unsafe { dn_device_on_frame(s, &raw const g2_alloc) };
    assert_eq!(g2_rc, DN_OK);
    let mut tx = DnCanFrame::default();
    // SAFETY: `s` is live and disjoint from `tx`.
    let g2_tx_rc = unsafe { dn_device_pending_tx(s, &raw mut tx, ptr::null_mut()) };
    assert_eq!(
        g2_tx_rc, DN_EMPTY,
        "UCMM-only device must not respond on Group 2 Msg 6"
    );

    // UCMM Open request from peer MAC 1 on Group 3 (`0x781`), targeting MAC 6, source_id 0 -> responds on 0x746.
    let ucmm_open = DnCanFrame {
        id: 0x780 | 1,
        len: 4,
        data: [6, 0x4B, 0x00, 0x30, 0, 0, 0, 0],
    };
    // SAFETY: `s` is live and disjoint from `ucmm_open`.
    let open_rc = unsafe { dn_device_on_frame(s, &raw const ucmm_open) };
    assert_eq!(open_rc, DN_OK);
    // SAFETY: `s` is live and disjoint from `tx`.
    let open_tx_rc = unsafe { dn_device_pending_tx(s, &raw mut tx, ptr::null_mut()) };
    assert_eq!(
        open_tx_rc, DN_OK,
        "UCMM-only device must reply to UCMM Open"
    );
    assert_eq!(
        tx.id, 0x746,
        "UCMM Open reply transmits on Group 3 server MAC 6 (0x740 | 6)"
    );
    assert_eq!(tx.data[0], 1, "UCMM Open reply targets peer MAC 1");
    assert_eq!(tx.data[1], 0xCB, "UCMM Open reply service 0xCB");

    // SAFETY: `s` is live.
    assert_eq!(unsafe { dn_device_deinit(s) }, DN_OK, "deinit");
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
#[derive(Default)]
struct FailSavePlant {
    fail_save: core::cell::Cell<bool>,
    resets: core::cell::Cell<u32>,
    last_reset: core::cell::Cell<Option<u8>>,
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_mfc_int(
    _ctx: *mut c_void,
    out: *mut mfc::DnMfcIntInputs,
) -> DnCipStatus {
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe { out.write(mfc::DnMfcIntInputs::default()) };
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_emfc_int(
    _ctx: *mut c_void,
    out: *mut emfc::DnEmfcIntInputs,
) -> DnCipStatus {
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe { out.write(emfc::DnEmfcIntInputs::default()) };
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_mfc_real(
    _ctx: *mut c_void,
    out: *mut mfc::DnMfcRealInputs,
) -> DnCipStatus {
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe { out.write(mfc::DnMfcRealInputs::default()) };
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_emfc_real(
    _ctx: *mut c_void,
    out: *mut emfc::DnEmfcRealInputs,
) -> DnCipStatus {
    // SAFETY: `out` is a valid local struct pointer supplied by `ProcessCallbacks`.
    unsafe { out.write(emfc::DnEmfcRealInputs::default()) };
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_apply_int(
    _ctx: *mut c_void,
    _upd: *const profiles::DnIntOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_apply_real(
    _ctx: *mut c_void,
    _upd: *const profiles::DnRealOutputUpdate,
) -> DnCipStatus {
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_write_std(
    ctx: *mut c_void,
    key: profiles::DnStandardKey,
    _val: *const profiles::DnStandardValue,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `FailSavePlant`.
    let plant = unsafe { &*(ctx.cast::<FailSavePlant>()) };
    if matches!(key.class_id, 0x31..=0x33) && key.attribute_id == 3 && plant.fail_save.get() {
        return CipGeneralStatusAbi::StoreOperationFailure as u8;
    }
    0
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe extern "C" fn fail_save_on_reset(ctx: *mut c_void, kind: DnResetType) {
    // SAFETY: Test binds `ctx` to stack-owned `FailSavePlant`.
    let plant = unsafe { &*(ctx.cast::<FailSavePlant>()) };
    plant.resets.set(plant.resets.get() + 1);
    plant.last_reset.set(Some(kind));
}

/// Delivers a Group 2 frame and peeks the expected single pending reply frame.
///
/// # Safety
/// `s` must point to a live, fixed-address `DnDeviceStorage`.
#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe fn deliver_g2_and_peek_reply(
    s: *mut DnDeviceStorage,
    frame: DnCanFrame,
) -> (DnCanFrame, u32) {
    // SAFETY: Caller guarantees `s` is live and disjoint from stack-owned `frame`.
    let rx_rc = unsafe { dn_device_on_frame(s, &raw const frame) };
    assert_eq!(rx_rc, DN_OK, "delivering Group 2 frame must succeed");
    let mut rsp = DnCanFrame::default();
    let mut tok = 0u32;
    // SAFETY: Caller guarantees `s` is live and disjoint from stack locals.
    let tx_rc = unsafe { dn_device_pending_tx(s, &raw mut rsp, &raw mut tok) };
    assert_eq!(tx_rc, DN_OK, "Group 2 reply frame must be pending");
    (rsp, tok)
}

/// Allocates Explicit+Poll and verifies a `0x19` backend store failure keeps Poll Configuring.
///
/// # Safety
/// `s` must point to a live, fixed-address `DnDeviceStorage` in `Online` `Group2Only` mode.
#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
unsafe fn verify_poll_open_store_failure(s: *mut DnDeviceStorage, plant: &FailSavePlant, mac: u16) {
    let alloc = DnCanFrame {
        id: 0x400 | (mac << 3) | 6,
        len: 6,
        data: [1, 0x4b, 3, 1, 3, 1, 0, 0],
    };
    // SAFETY: Caller guarantees `s` is live.
    let (alloc_rsp, alloc_tok) = unsafe { deliver_g2_and_peek_reply(s, alloc) };
    assert_eq!(alloc_rsp.data[1], 0xcb, "allocate reply must succeed");
    // SAFETY: Caller guarantees `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, alloc_tok, 1) };
    assert_eq!(rc, DN_OK, "alloc tx complete");

    let store_fail = CipGeneralStatusAbi::StoreOperationFailure as u8;
    plant.fail_save.set(true);
    let set_epr = DnCanFrame {
        id: 0x400 | (mac << 3) | 4,
        len: 7,
        data: [1, 0x10, 5, 2, 9, 100, 0, 0],
    };
    // SAFETY: Caller guarantees `s` is live.
    let (err_rsp, err_tok) = unsafe { deliver_g2_and_peek_reply(s, set_epr) };
    assert_eq!(
        (
            err_rsp.len,
            err_rsp.data[1],
            err_rsp.data[2],
            err_rsp.data[3]
        ),
        (4, 0x94, store_fail, 0xff),
        "failed Data_Type NV sync on Poll open must return CIP 0x19"
    );
    // SAFETY: Caller guarantees `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, err_tok, 1) };
    assert_eq!(rc, DN_OK, "error reply tx complete");

    let mut buf = [0u8; 8];
    // SAFETY: Caller guarantees `s` is live.
    let state_res = unsafe { dispatch_raw(s, attr_req(0x0e, 5, 2, 1), &[], &mut buf) };
    assert_eq!(
        (state_res, buf[0]),
        ((DN_OK, 1), 1),
        "Poll connection must stay Configuring (1) after 0x19"
    );
    // SAFETY: Caller guarantees `s` is live.
    let epr_res = unsafe { dispatch_raw(s, attr_req(0x0e, 5, 2, 9), &[], &mut buf) };
    assert_eq!(
        (epr_res, u16::from_le_bytes([buf[0], buf[1]])),
        ((DN_OK, 2), 0),
        "Poll EPR must stay 0 after 0x19"
    );
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
#[test]
fn mfc_propagates_io_open_and_reset_store_errors() {
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let plant = FailSavePlant::default();
    let cfg = DnDeviceConfig {
        mode: DN_MODE_GROUP2_ONLY,
        ..base_config(2, 0)
    };
    let dev_hooks = DnDeviceHooks {
        ctx: (&raw const plant).cast_mut().cast(),
        on_reset: Some(fail_save_on_reset),
        ..DnDeviceHooks::default()
    };
    let hooks = mfc::DnMfcHooks {
        ctx: (&raw const plant).cast_mut().cast(),
        capabilities: profiles::DN_PROFILE_CAP_ACTUATOR | profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(fail_save_mfc_int),
        apply_int_outputs: Some(fail_save_apply_int),
        read_real_inputs: Some(fail_save_mfc_real),
        apply_real_outputs: Some(fail_save_apply_real),
        write_standard: Some(fail_save_write_std),
        ..mfc::DnMfcHooks::default()
    };
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_mfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            &raw const dev_hooks,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "MFC init must succeed");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 18, 20) };
    assert_eq!(rc, DN_OK, "selecting MFC REAL Poll pair (18, 20)");
    // SAFETY: `s` is live.
    unsafe { bring_online(s) };
    // SAFETY: `s` is live and online.
    unsafe { verify_poll_open_store_failure(s, &plant, 2) };

    plant.fail_save.set(false);
    let set_epr = DnCanFrame {
        id: 0x414,
        len: 7,
        data: [1, 0x10, 5, 2, 9, 100, 0, 0],
    };
    // SAFETY: `s` is live.
    let (ok_rsp, ok_tok) = unsafe { deliver_g2_and_peek_reply(s, set_epr) };
    assert_eq!(ok_rsp.data[1], 0x90, "retry Set EPR must succeed");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, ok_tok, 1) };
    assert_eq!(rc, DN_OK, "set EPR tx complete");

    let mut buf = [0u8; 8];
    // SAFETY: `s` is live.
    let state_res = unsafe { dispatch_raw(s, attr_req(0x0e, 5, 2, 1), &[], &mut buf) };
    assert_eq!(
        (state_res, buf[0]),
        ((DN_OK, 1), 3),
        "Poll connection must become Established (3) once store succeeds"
    );

    let store_fail = i32::from(CipGeneralStatusAbi::StoreOperationFailure as u8);
    plant.fail_save.set(true);
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_reset(s, IdentityResetType::RestoreOutOfBox as u8) };
    assert_eq!(
        (rc, plant.resets.get(), plant.last_reset.get()),
        (store_fail, 1, Some(1)),
        "dn_device_reset(1) must propagate 0x19 and still invoke on_reset once"
    );
    // SAFETY: `s` is live.
    let (rc, written) = unsafe { dispatch_raw(s, svc_req(0x05, 1, 1), &[1], &mut buf) };
    assert_eq!(
        (rc, written, plant.resets.get()),
        (store_fail, 0, 2),
        "local dispatch Reset(1) must propagate 0x19 and invoke on_reset once"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(
    feature = "group2-only",
    feature = "poll",
    feature = "mfc",
    feature = "emfc"
))]
#[test]
fn emfc_propagates_io_open_error_and_single_on_reset_for_wire_reset() {
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let plant = FailSavePlant::default();
    let cfg = DnDeviceConfig {
        mode: DN_MODE_GROUP2_ONLY,
        ..base_config(3, 0)
    };
    let dev_hooks = DnDeviceHooks {
        ctx: (&raw const plant).cast_mut().cast(),
        on_reset: Some(fail_save_on_reset),
        ..DnDeviceHooks::default()
    };
    let hooks = emfc::DnEmfcHooks {
        ctx: (&raw const plant).cast_mut().cast(),
        capabilities: emfc::DN_PROFILE_CAP_EMFC_DEFAULT | profiles::DN_PROFILE_CAP_REAL,
        read_int_inputs: Some(fail_save_emfc_int),
        apply_int_outputs: Some(fail_save_apply_int),
        read_real_inputs: Some(fail_save_emfc_real),
        apply_real_outputs: Some(fail_save_apply_real),
        write_standard: Some(fail_save_write_std),
        ..emfc::DnEmfcHooks::default()
    };
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            &raw const dev_hooks,
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "EMFC init must succeed");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_select_predefined(s, DeviceNetAllocFlag::Poll as u8, 23, 20) };
    assert_eq!(rc, DN_OK, "selecting EMFC REAL Poll pair (23, 20)");
    // SAFETY: `s` is live.
    unsafe { bring_online(s) };
    // SAFETY: `s` is live and online.
    unsafe { verify_poll_open_store_failure(s, &plant, 3) };

    // Wire Reset(1): reply confirms first; Retry must not fire reset, Sent must fire once.
    let wire_reset = DnCanFrame {
        id: 0x41c,
        len: 5,
        data: [1, 0x05, 1, 1, 1, 0, 0, 0],
    };
    // SAFETY: `s` is live.
    let (rst_rsp, rst_tok) = unsafe { deliver_g2_and_peek_reply(s, wire_reset) };
    assert_eq!(
        (rst_rsp.len, rst_rsp.data[1]),
        (2, 0x85),
        "wire Reset(1) must reply with 0x85 before executing reset"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, rst_tok, 0) };
    assert_eq!(
        (rc, plant.resets.get()),
        (DN_OK, 0),
        "cancelled TX completion must not execute wire reset"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_tx_complete(s, rst_tok, 1) };
    assert_eq!(
        (rc, plant.resets.get(), plant.last_reset.get()),
        (DN_OK, 1, Some(1)),
        "confirmed wire Reset(1) must invoke on_reset once even on 0x19 backend error"
    );

    let mut next_frame = DnCanFrame::default();
    let mut next_tok = 0u32;
    // SAFETY: `s` is live and disjoint from locals.
    let rc = unsafe { dn_device_pending_tx(s, &raw mut next_frame, &raw mut next_tok) };
    assert_eq!(
        (rc, next_frame.id),
        (DN_OK, 0x41f),
        "wire Reset(1) must restart Duplicate MAC admission for MAC 3"
    );

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(feature = "custom-objects")]
const fn ro_attr(class_id: u16, instance_id: u16, attr_id: u16) -> DnCustomAttrSpec {
    DnCustomAttrSpec {
        class_id,
        instance_id,
        attr_id,
        access: DN_ATTR_ACCESS_RO,
    }
}

#[cfg(feature = "custom-objects")]
#[derive(Default)]
struct CustomProbeCtx {
    attr_reads: core::cell::Cell<u32>,
    class_calls: core::cell::Cell<u32>,
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn probe_custom_attr_read(
    ctx: *mut c_void,
    class_id: u16,
    instance_id: u16,
    _attr_id: u16,
    out_data: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomProbeCtx`.
    let probe = unsafe { &*(ctx.cast::<CustomProbeCtx>()) };
    probe.attr_reads.set(probe.attr_reads.get() + 1);
    if out_cap < 2 || out_data.is_null() {
        return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
    }
    let payload = [class_id.to_le_bytes()[0], instance_id.to_le_bytes()[0]];
    // SAFETY: `out_data` is valid for at least 2 writable bytes.
    unsafe { ptr::copy_nonoverlapping(payload.as_ptr(), out_data, 2) };
    // SAFETY: `out_len` is valid and writable.
    unsafe { out_len.write(2) };
    0
}

#[cfg(feature = "custom-objects")]
unsafe extern "C" fn probe_custom_class_dispatch(
    ctx: *mut c_void,
    _req: *const DnRequest,
    _in_data: *const u8,
    _in_len: usize,
    out_data: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
    _out_additional: *mut u8,
    _out_has_additional: *mut u8,
) -> DnCipStatus {
    // SAFETY: Test binds `ctx` to stack-owned `CustomProbeCtx`.
    let probe = unsafe { &*(ctx.cast::<CustomProbeCtx>()) };
    probe.class_calls.set(probe.class_calls.get() + 1);
    if out_cap < 1 || out_data.is_null() {
        return CipGeneralStatusAbi::ReplyDataTooLarge as u8;
    }
    // SAFETY: `out_data` is valid for at least 1 writable byte.
    unsafe { out_data.write(0x77) };
    // SAFETY: `out_len` is valid and writable.
    unsafe { out_len.write(1) };
    0
}

/// Registers Generic Assembly 100 and checks missing vs existing Assembly custom attrs.
///
/// # Safety
/// `s` must point to a live, fixed-address `DnDeviceStorage` in generic offline mode.
#[cfg(feature = "custom-objects")]
unsafe fn verify_generic_assembly_custom_attrs(
    s: *mut DnDeviceStorage,
    probe: &CustomProbeCtx,
    expected_reads: u32,
) {
    let mut asm_ctx = CustomTestCtx {
        input_bytes: [1, 2, 3, 4],
        ..CustomTestCtx::default()
    };
    let asm_spec = DnAssemblySpec {
        instance_id: 100,
        direction: DN_IO_DIR_INPUT,
        byte_len: 4,
    };
    let asm_hooks = DnAssemblyHooks {
        ctx: (&raw mut asm_ctx).cast(),
        assemblies: &raw const asm_spec,
        assembly_count: 1,
        read_assembly: Some(generic_asm_read),
        write_assembly: None,
    };
    // SAFETY: Stack-owned hooks and spec are valid.
    let rc = unsafe { dn_device_set_assemblies(s, &raw const asm_hooks) };
    assert_eq!(rc, DN_OK, "registering generic assembly 100");

    let not_exist = i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8);
    let mut buf = [0u8; 8];
    for attr in [100u16, 101] {
        // SAFETY: Caller guarantees `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x04, 99, attr), &[], &mut buf) };
        assert_eq!(
            (rc, probe.attr_reads.get()),
            (not_exist, expected_reads),
            "missing assembly 0x04/99/{attr} must return 0x16 without invoking C"
        );
    }
    // SAFETY: Caller guarantees `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x04, 100, 101), &[], &mut buf) };
    assert_eq!(
        (rc, len, buf[0], buf[1], probe.attr_reads.get()),
        (DN_OK, 2, 0x04, 100, expected_reads + 1),
        "existing assembly 0x04/100/101 must dispatch to C"
    );
}

#[cfg(feature = "custom-objects")]
const GENERIC_PROBE_ATTRS: [DnCustomAttrSpec; 14] = [
    ro_attr(0x01, 2, 100),
    ro_attr(0x02, 2, 100),
    ro_attr(0x03, 2, 100),
    ro_attr(0x04, 99, 100),
    ro_attr(0x04, 0, 101),
    ro_attr(0x05, 1, 100),
    ro_attr(0x05, 6, 100),
    ro_attr(0x05, 99, 100),
    ro_attr(0x2b, 1, 100),
    ro_attr(0x2b, 2, 101),
    ro_attr(0x30, 1, 100),
    ro_attr(0x34, 1, 100),
    ro_attr(0x77, 1, 100),
    ro_attr(0x64, 1, 100),
];

#[cfg(feature = "custom-objects")]
#[test]
fn ffi_vendor_attribute_ranges_are_checked_at_registration_and_dispatch() {
    // CIP Vol. 1 Ed. 3.37 Table 4-10.6. Extended IDs are supported locally
    // even when the selected DeviceNet body format uses one-byte attributes.
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let cfg = base_config(6, 0);
    let probe = CustomProbeCtx::default();
    // SAFETY: Config and fixed-address storage are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "generic device init");

    for (attr_id, expected) in [
        (0x63, DN_INVALID),
        (0x64, DN_OK),
        (0xC7, DN_OK),
        (0xC8, DN_INVALID),
        (0xFF, DN_INVALID),
        (0x100, DN_INVALID),
        (0x2FF, DN_INVALID),
        (0x300, DN_OK),
        (0x4FF, DN_OK),
        (0x500, DN_INVALID),
        (0x8FF, DN_INVALID),
        (0x900, DN_OK),
        (0xCFF, DN_OK),
        (0xD00, DN_INVALID),
        (u16::MAX, DN_INVALID),
    ] {
        let spec = ro_attr(1, 1, attr_id);
        let hooks = DnCustomAttrHooks {
            ctx: (&raw const probe).cast_mut().cast(),
            attrs: &raw const spec,
            attr_count: 1,
            read_attr: Some(probe_custom_attr_read),
            write_attr: None,
        };
        // SAFETY: The descriptor is copied on registration. Probe outlives the device.
        let rc = unsafe { dn_device_set_custom_attributes(s, &raw const hooks) };
        assert_eq!(rc, expected, "vendor attribute 0x{attr_id:04x}");
        if expected == DN_OK {
            let mut out = [0u8; 2];
            // SAFETY: `s` is live and disjoint from output.
            let result = unsafe { dispatch_raw(s, attr_req(0x0e, 1, 1, attr_id), &[], &mut out) };
            assert_eq!(
                result,
                (DN_OK, 2),
                "dispatch vendor attribute 0x{attr_id:04x}"
            );
        }
    }
    assert_eq!(probe.attr_reads.get(), 6, "one callback per legal boundary");
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(feature = "custom-objects")]
#[test]
fn custom_attrs_reject_nonexistent_instances_and_classes_on_generic_device() {
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let cfg = base_config(6, 0);
    let probe = CustomProbeCtx::default();

    // SAFETY: Stack-owned storage and config are valid and disjoint.
    let rc = unsafe { dn_device_init(s, DN_DEVICE_STORAGE_BYTES, &raw const cfg, 0, ptr::null()) };
    assert_eq!(rc, DN_OK, "generic init must succeed");

    let custom_cls = 0x64u16;
    let cls_hooks = DnCustomClassHooks {
        ctx: (&raw const probe).cast_mut().cast(),
        dispatch: Some(probe_custom_class_dispatch),
        class_ids: &raw const custom_cls,
        class_count: 1,
    };
    // SAFETY: Stack-owned hooks and class ID are valid.
    let rc = unsafe { dn_device_set_custom_classes(s, &raw const cls_hooks) };
    assert_eq!(rc, DN_OK, "registering custom class 0x64");

    let attr_hooks = DnCustomAttrHooks {
        ctx: (&raw const probe).cast_mut().cast(),
        attrs: GENERIC_PROBE_ATTRS.as_ptr(),
        attr_count: GENERIC_PROBE_ATTRS.len(),
        read_attr: Some(probe_custom_attr_read),
        write_attr: None,
    };
    // SAFETY: Stack-owned hooks and static specs are valid.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
    assert_eq!(rc, DN_OK, "registering explicit and wildcard custom attrs");

    let not_exist = i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8);
    let path_unknown = i32::from(CipGeneralStatusAbi::PathDestinationUnknown as u8);
    let has_ack = cfg!(all(
        any(feature = "group2-only", feature = "ucmm"),
        any(feature = "cos", feature = "cyclic")
    ));
    let mut buf = [0u8; 8];

    for (cls, inst, attr) in [
        (0x01u16, 2u16, 100u16),
        (0x02, 2, 100),
        (0x03, 2, 100),
        (0x05, 1, 100),
        (0x05, 6, 100),
        (0x05, 99, 100),
    ] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, cls, inst, attr), &[], &mut buf) };
        assert_eq!(
            (rc, probe.attr_reads.get()),
            (not_exist, 0),
            "explicit 0x{cls:02x}/{inst}/{attr} must return 0x16 without invoking C"
        );
    }

    for (cls, inst, attr) in [
        (0x04u16, 99u16, 100u16),
        (0x04, 100, 101),
        (0x30, 1, 100),
        (0x34, 1, 100),
        (0x77, 1, 100),
    ] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, cls, inst, attr), &[], &mut buf) };
        assert_eq!(
            (rc, probe.attr_reads.get()),
            (path_unknown, 0),
            "non-existent class 0x{cls:02x}/{inst}/{attr} must return 0x05 without invoking C"
        );
    }

    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x2b, 2, 101), &[], &mut buf) };
    assert_eq!(
        (rc, probe.attr_reads.get()),
        (if has_ack { not_exist } else { path_unknown }, 0),
        "0x2B/2/101 must never invoke C"
    );
    // SAFETY: `s` is live.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x2b, 1, 100), &[], &mut buf) };
    let expected_reads = u32::from(has_ack);
    assert_eq!(
        (rc, probe.attr_reads.get()),
        (if has_ack { DN_OK } else { path_unknown }, expected_reads),
        "0x2B/1/100 must dispatch only when Ack Handler exists"
    );

    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x64, 1, 100), &[], &mut buf) };
    assert_eq!(
        (
            rc,
            len,
            buf[0],
            probe.class_calls.get(),
            probe.attr_reads.get()
        ),
        (DN_OK, 1, 0x77, 1, expected_reads),
        "0x64/1/100 must route to custom_classes.dispatch instead of custom_attrs"
    );

    // SAFETY: `s` is live and offline.
    unsafe { verify_generic_assembly_custom_attrs(s, &probe, expected_reads) };

    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "deinit");
}

#[cfg(all(feature = "custom-objects", feature = "mfc", feature = "emfc"))]
#[test]
fn mfc_custom_attrs_reject_disabled_classes_and_missing_instances() {
    // Vol. 1 Ed. 3.37 Table B-1.1: 0x05 for an unknown class and 0x16
    // for a missing instance of a supported class.
    let unknown_class = i32::from(CipGeneralStatusAbi::PathDestinationUnknown as u8);
    let not_exist = i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8);
    let mut buf = [0u8; 8];
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let cfg = base_config(4, 0);
    let mut ctx = ProfileAppCtx::default();
    let hooks = mfc::DnMfcHooks {
        ctx: (&raw mut ctx).cast(),
        capabilities: 0,
        read_int_inputs: Some(read_mfc_int),
        apply_int_outputs: Some(apply_profile_int),
        ..mfc::DnMfcHooks::default()
    };
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_mfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "MFC init without actuator/gas_cal");

    let probe = CustomProbeCtx::default();
    let specs = [
        ro_attr(0x30, 2, 100),
        ro_attr(0x31, 1, 100),
        ro_attr(0x31, 2, 101),
        ro_attr(0x32, 1, 100),
        ro_attr(0x32, 0, 102),
        ro_attr(0x33, 2, 100),
        ro_attr(0x34, 1, 100),
        ro_attr(0x34, 0, 102),
    ];
    let attr_hooks = DnCustomAttrHooks {
        ctx: (&raw const probe).cast_mut().cast(),
        attrs: specs.as_ptr(),
        attr_count: specs.len(),
        read_attr: Some(probe_custom_attr_read),
        write_attr: None,
    };
    // SAFETY: Stack-owned hooks and specs are valid.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
    assert_eq!(rc, DN_OK, "registering MFC custom attrs");

    for (cls, inst, attr, expected) in [
        (0x30u16, 2u16, 100u16, not_exist),
        (0x31, 2, 101, not_exist),
        (0x32, 1, 100, unknown_class),
        (0x32, 1, 102, unknown_class),
        (0x33, 2, 100, not_exist),
        (0x34, 1, 100, unknown_class),
        (0x34, 1, 102, unknown_class),
    ] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, cls, inst, attr), &[], &mut buf) };
        assert_eq!(
            (rc, probe.attr_reads.get()),
            (expected, 0),
            "MFC invalid path 0x{cls:02x}/{inst}/{attr} must fail without calling C"
        );
    }
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x31, 1, 100), &[], &mut buf) };
    assert_eq!(
        (rc, len, buf[0], buf[1], probe.attr_reads.get()),
        (DN_OK, 2, 0x31, 1, 1),
        "MFC valid 0x31/1/100 must dispatch to C"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "MFC deinit");
}

#[cfg(all(feature = "custom-objects", feature = "mfc", feature = "emfc"))]
#[test]
fn emfc_custom_attrs_reject_missing_gas_slots_and_sensors() {
    let not_exist = i32::from(CipGeneralStatusAbi::ObjectDoesNotExist as u8);
    let mut buf = [0u8; 8];
    let mut storage = zero_storage();
    let s = &raw mut storage;
    let cfg = base_config(5, 0);
    let mut plant = CalPlant::default();
    let hooks = cal_hooks(&mut plant);
    // SAFETY: Stack-owned storage, config, and hooks are valid and disjoint.
    let rc = unsafe {
        dn_emfc_init(
            s,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            ptr::null(),
            &raw const hooks,
        )
    };
    assert_eq!(rc, DN_OK, "EMFC init with 12 gas slots");

    let probe = CustomProbeCtx::default();
    let specs = [
        ro_attr(0x31, 4, 100),
        ro_attr(0x34, 1, 100),
        ro_attr(0x34, 99, 101),
        ro_attr(0x34, 0, 102),
    ];
    let attr_hooks = DnCustomAttrHooks {
        ctx: (&raw const probe).cast_mut().cast(),
        attrs: specs.as_ptr(),
        attr_count: specs.len(),
        read_attr: Some(probe_custom_attr_read),
        write_attr: None,
    };
    // SAFETY: Stack-owned hooks and specs are valid.
    let rc = unsafe { dn_device_set_custom_attributes(s, &raw const attr_hooks) };
    assert_eq!(rc, DN_OK, "registering EMFC custom attrs");

    let visits = plant.gas_visits.get();
    for (cls, inst, attr) in [(0x31u16, 4u16, 100u16), (0x34, 99, 101), (0x34, 99, 102)] {
        // SAFETY: `s` is live.
        let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, cls, inst, attr), &[], &mut buf) };
        assert_eq!(
            (rc, probe.attr_reads.get()),
            (not_exist, 0),
            "EMFC non-existent 0x{cls:02x}/{inst}/{attr} must return 0x16 without calling C"
        );
    }
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x34, 1, 100), &[], &mut buf) };
    assert_eq!(
        (rc, len, buf[0], buf[1], probe.attr_reads.get()),
        (DN_OK, 2, 0x34, 1, 1),
        "EMFC explicit valid gas slot 0x34/1/100 must dispatch to C"
    );
    // SAFETY: `s` is live.
    let (rc, len) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x34, 12, 102), &[], &mut buf) };
    assert_eq!(
        (rc, len, buf[0], buf[1], probe.attr_reads.get()),
        (DN_OK, 2, 0x34, 12, 2),
        "EMFC wildcard valid gas slot 0x34/12/102 must dispatch to C"
    );
    assert_eq!(
        plant.gas_visits.get(),
        visits + 4,
        "one slot lookup per gas request"
    );
    plant.gas_error.set(Some(CipError::ResourceUnavailable));
    // SAFETY: `s` is live and the synchronous callbacks borrow stack-owned data.
    let (rc, _) = unsafe { dispatch_raw(s, attr_req(0x0e, 0x34, 12, 102), &[], &mut buf) };
    assert_eq!(
        (rc, plant.gas_visits.get(), probe.attr_reads.get()),
        (
            i32::from(CipError::ResourceUnavailable.as_u8()),
            visits + 5,
            2
        ),
        "propagate a dynamic gas backend error without invoking the vendor attribute"
    );
    // SAFETY: `s` is live.
    let rc = unsafe { dn_device_deinit(s) };
    assert_eq!(rc, DN_OK, "EMFC deinit");
}

#[test]
fn failed_nv_initialization_releases_the_slot_for_a_fresh_device() {
    unsafe extern "C" fn fail_load(
        _: *mut c_void,
        _: DnNvKey,
        _: *mut u8,
        _: usize,
        _: *mut usize,
    ) -> DnNvStatus {
        DN_NV_ERROR
    }
    let mut storage = mem::MaybeUninit::<DnDeviceStorage>::zeroed();
    let device = storage.as_mut_ptr();
    let config = base_config(4, 0);
    let mut ctx = NvAndProdCtx::default();
    let hooks = DnDeviceHooks {
        nv_load: Some(fail_load),
        ..nv_only_hooks(&mut ctx)
    };
    let init = |hooks: Option<&DnDeviceHooks>| {
        let raw = hooks.map_or(ptr::null(), ptr::from_ref);
        // SAFETY: The config and optional hooks are live and disjoint from the
        // stable, zeroed storage. Reads and updates are serialized.
        unsafe {
            dn_device_init(
                device,
                DN_DEVICE_STORAGE_BYTES,
                &raw const config,
                0x1a,
                raw,
            )
        }
    };
    assert_eq!(
        init(Some(&hooks)),
        i32::from(CipError::StoreOperationFailure.as_u8())
    );
    // SAFETY: The handle has an initialized lifecycle tag after the failed init.
    assert_eq!(unsafe { dn_device_deinit(device) }, DN_STATE);
    assert_eq!(init(None), DN_OK);
    // SAFETY: No CAN transmission is in flight on the newly initialized handle.
    assert_eq!(unsafe { dn_device_deinit(device) }, DN_OK);
}

#[test]
fn invalid_instance_one_identity_never_occupies_the_device_slot() {
    let mut storage = zero_storage();
    let device = &raw mut storage;
    let good = base_config(2, 0);
    for (cfg, ty) in [
        (
            DnDeviceConfig {
                vendor_id: 0,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                vendor_id: 0xFF00,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                vendor_id: 0xFFFF,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                product_code: 0,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                serial_number: 0,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                major_revision: 0,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                major_revision: 128,
                ..good
            },
            0x27,
        ),
        (
            DnDeviceConfig {
                minor_revision: 0,
                ..good
            },
            0x27,
        ),
        (good, 0xC8),
    ] {
        // SAFETY: Failed initialization leaves the zero-initialized device slot reusable.
        let rc = unsafe {
            dn_device_init(
                device,
                DN_DEVICE_STORAGE_BYTES,
                &raw const cfg,
                ty,
                ptr::null(),
            )
        };
        assert_eq!(rc, DN_INVALID, "invalid Identity {cfg:?}, type {ty}");
    }
    let valid = DnDeviceConfig {
        major_revision: 127,
        minor_revision: 255,
        ..good
    };
    // SAFETY: All failed calls left the slot available. No callback is registered.
    let rc = unsafe {
        dn_device_init(
            device,
            DN_DEVICE_STORAGE_BYTES,
            &raw const valid,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK);
    // SAFETY: The slot is live with no driver accesses.
    let rc = unsafe { dn_device_deinit(device) };
    assert_eq!(rc, DN_OK);
}

#[test]
fn product_name_accepts_32_latin1_characters_and_preserves_prior_value_on_error() {
    let mut storage = zero_storage();
    let device = &raw mut storage;
    let config = base_config(2, 0);
    // SAFETY: Config and zeroed device storage are disjoint.
    let rc = unsafe {
        dn_device_init(
            device,
            DN_DEVICE_STORAGE_BYTES,
            &raw const config,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK);
    let set = |name: &[u8]| {
        // SAFETY: Device is live, and the slice remains valid throughout the call.
        unsafe { dn_device_set_product_name(device, name.as_ptr(), name.len()) }
    };
    let name = core::array::from_fn::<_, 64, _>(|i| if i % 2 == 0 { 0xC3 } else { 0xA9 });
    assert_eq!(set(&name), DN_OK);
    assert_eq!(set(&[b'A'; 33]), DN_INVALID);
    assert_eq!(
        set(&[0xE2, 0x82, 0xAC]),
        DN_INVALID,
        "euro is outside Latin-1"
    );
    assert_eq!(set(&[0xC3]), DN_INVALID, "truncated UTF-8");
    let mut data = [0; 33];
    // SAFETY: Device and output are separate stack objects.
    let res = unsafe { dispatch_raw(device, attr_req(0x0E, 1, 1, 7), &[], &mut data) };
    assert_eq!(res, (DN_OK, 33));
    assert_eq!(data[0], 32);
    assert_eq!(data[1..], [0xE9; 32]);
    // SAFETY: The device is live and no driver TX was submitted.
    let rc = unsafe { dn_device_deinit(device) };
    assert_eq!(rc, DN_OK);
}

#[test]
fn timeout_actions_are_per_instance_latched_and_cleared_by_reset() {
    use devicenet_core::ObjectDictionary;
    use devicenet_core::protocol::WatchdogTimeoutAction;
    let mut storage = zero_storage();
    let device = &raw mut storage;
    let cfg = base_config(5, 0);
    // SAFETY: Config and empty storage are separate stack values.
    let rc = unsafe {
        dn_device_init(
            device,
            DN_DEVICE_STORAGE_BYTES,
            &raw const cfg,
            0x27,
            ptr::null(),
        )
    };
    assert_eq!(rc, DN_OK);
    let notify = |instance, action| {
        // SAFETY: All test accesses to the live slot are serialized.
        let rc = unsafe {
            run(device, |dev| {
                dev.dictionary_mut().connection_timed_out(instance, action);
                DN_OK
            })
        };
        assert_eq!(rc, DN_OK);
    };
    let take = |instance| {
        let mut action = 0xff;
        // SAFETY: action is writable and disjoint from the live device.
        let rc = unsafe { dn_device_take_timeout(device, instance, &raw mut action) };
        (rc, action)
    };
    assert_eq!(take(0), (DN_INVALID, 0xFF));
    assert_eq!(take(7), (DN_INVALID, 0xFF));
    assert_eq!(take(2), (DN_EMPTY, 0xFF));
    notify(2, WatchdogTimeoutAction::TimedOut);
    notify(6, WatchdogTimeoutAction::AutoDelete);
    notify(6, WatchdogTimeoutAction::DeferredDelete);
    // SAFETY: A null destination must fail without consuming the latch.
    let rc = unsafe { dn_device_take_timeout(device, 2, ptr::null_mut()) };
    assert_eq!(rc, DN_INVALID);
    assert_eq!(take(2), (DN_OK, 0));
    assert_eq!(take(2), (DN_EMPTY, 0xFF));
    assert_eq!(take(6), (DN_OK, 3));
    notify(4, WatchdogTimeoutAction::AutoReset);
    assert_eq!(take(4), (DN_OK, 2));
    notify(1, WatchdogTimeoutAction::AutoDelete);
    // SAFETY: Device is live and no driver TX is outstanding.
    let rc = unsafe { dn_device_reset(device, 0) };
    assert_eq!(rc, DN_OK);
    assert_eq!(take(1), (DN_EMPTY, 0xFF));
    // SAFETY: The live storage has no pending caller references.
    let rc = unsafe { dn_device_deinit(device) };
    assert_eq!(rc, DN_OK);
}

#[test]
fn default_switch_axis_remains_fixed_across_nv_binding_samples_and_reset() {
    for (m, b, after_boot, after_reset, nv_mac, nv_baud) in [
        (
            DN_SWITCH_DEFAULT,
            DN_SWITCH_DEFAULT,
            (10, 1),
            (10, 1),
            44,
            2,
        ),
        (
            DN_SWITCH_DEFAULT,
            DN_SWITCH_HARDWARE,
            (10, 0),
            (10, 2),
            44,
            2,
        ),
        (
            DN_SWITCH_HARDWARE,
            DN_SWITCH_DEFAULT,
            (0, 1),
            (12, 1),
            12,
            2,
        ),
        (
            DN_SWITCH_DEFAULT,
            DN_SWITCH_SOFTWARE,
            (10, 2),
            (10, 2),
            44,
            2,
        ),
    ] {
        let cfg = DnDeviceConfig {
            switches: DnSwitchConfig {
                mac_switch_mode: m,
                baud_switch_mode: b,
                ..Default::default()
            },
            ..base_config(10, 1)
        };
        let mut nv = NvAndProdCtx {
            mac: Some(44),
            baud: Some(2),
            ..Default::default()
        };
        let hooks = nv_only_hooks(&mut nv);
        let mut slot = zero_storage();
        let s = &raw mut slot;
        // SAFETY: Initialized hooks, cfg, slot, and NV context stay disjoint throughout.
        let rc = unsafe {
            dn_device_init(
                s,
                DN_DEVICE_STORAGE_BYTES,
                &raw const cfg,
                0x27,
                &raw const hooks,
            )
        };
        assert_eq!(rc, DN_OK);
        let read = || {
            let mut mac = 0xff;
            let mut baud = 0xff;
            // SAFETY: The live slot and MAC destination are disjoint.
            let rc = unsafe { dn_device_mac_id(s, &raw mut mac) };
            assert_eq!(rc, DN_OK);
            // SAFETY: The live slot and baud destination are disjoint.
            let rc = unsafe { dn_device_baud_rate(s, &raw mut baud) };
            assert_eq!(rc, DN_OK);
            (mac, baud)
        };
        assert_eq!(read(), after_boot);
        // SAFETY: The slot is live and exclusively accessed.
        let rc = unsafe { dn_device_update_hardware_switches(s, 12, 2) };
        assert_eq!(rc, DN_OK);
        // SAFETY: The device is live and the NV context is still valid.
        let rc = unsafe { dn_device_reset(s, 0) };
        assert_eq!(rc, DN_OK);
        assert_eq!(read(), after_reset);
        assert_eq!((nv.mac, nv.baud), (Some(nv_mac), Some(nv_baud)));
        // SAFETY: No frame has been passed to a driver.
        let rc = unsafe { dn_device_deinit(s) };
        assert_eq!(rc, DN_OK);
    }
}
