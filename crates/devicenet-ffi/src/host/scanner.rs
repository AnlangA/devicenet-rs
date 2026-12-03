//! Multi-peer scheduled scanner and configuration-tool proxy ABI.
use super::session::DnSessionResult;
use crate::{
    DN_BUSY, DN_CONFLICT, DN_EMPTY, DN_HOST_DUPLICATE, DN_HOST_FULL, DN_HOST_UNKNOWN, DN_INVALID,
    DN_NET_AWAITING_IDENTITY, DN_NET_CHECKING, DN_NET_FAULT, DN_NET_ONLINE, DN_OK, DN_STATE,
    DN_TOO_SMALL, DnCanFrame, DnRequest, read_input_slice, valid, write_output_slice,
};
use core::mem::{self, MaybeUninit};
use devicenet_core::{MacId, Node, ObjectPath, Request};
use devicenet_host::{
    ClientError,
    io::{IoChannelConfig, IoError, IoFault, IoKind, IoMode, IoStatus},
    scanner::{PeerConfig, PeerStatus, Scanner, ScannerError},
};

type Engine = Scanner<4, 8, 128, 32, 2, 16>;
const CAPACITY: usize = 10240;
const LIVE: u32 = u32::from_le_bytes(*b"DNSC");

#[repr(C, align(8))]
pub struct DnScannerStorage {
    bytes: [u8; CAPACITY],
}

#[repr(C)]
struct ScannerSlot {
    marker: u32,
    engine: MaybeUninit<Engine>,
}

const _: () = assert!(
    mem::size_of::<ScannerSlot>() <= CAPACITY
        && mem::align_of::<ScannerSlot>() <= mem::align_of::<DnScannerStorage>()
        && !mem::needs_drop::<Engine>()
);

#[repr(C)]
pub struct DnIoConfig {
    interval_ms: u32,
    inhibit_ms: u32,
    reply_timeout_ms: u32,
    input_watchdog_ms: u32,
    input_size: u16,
    output_size: u16,
    remote: u8,
    mode: u8,
    flags: u8,
    multicast_group: u8,
    ack_retries: u8,
}

fn mac(v: u8) -> Result<MacId, i32> {
    MacId::new(v).ok_or(DN_INVALID)
}

fn kind(v: u8) -> Result<IoKind, i32> {
    use devicenet_core::protocol::connection;
    match v {
        connection::ALLOC_POLL => Ok(IoKind::Poll),
        connection::ALLOC_BIT_STROBE => Ok(IoKind::BitStrobe),
        connection::ALLOC_MULTICAST_POLL => Ok(IoKind::MulticastPoll),
        connection::ALLOC_COS => Ok(IoKind::ChangeOfState),
        connection::ALLOC_CYCLIC => Ok(IoKind::Cyclic),
        _ => Err(DN_INVALID),
    }
}

const DN_IO_ACKNOWLEDGED: u8 = 1;
const DN_IO_PRODUCE: u8 = 2;
const DN_IO_FLAGS_MASK: u8 = DN_IO_ACKNOWLEDGED | DN_IO_PRODUCE;

const DN_PEER_OFFLINE: u8 = 0;
const DN_PEER_DISCOVERING: u8 = 1;
const DN_PEER_ALLOCATING: u8 = 2;
const DN_PEER_CONFIGURING: u8 = 3;
const DN_PEER_GROUP2_ONLINE: u8 = 4;
const DN_PEER_UCMM_ONLINE: u8 = 5;
const DN_PEER_RECOVERING: u8 = 6;
const DN_PEER_REMOVING: u8 = 7;

const DN_IO_ACTIVE: u8 = 0;
const DN_IO_SUSPENDED: u8 = 1;
const DN_IO_INPUT_TIMEOUT: u8 = 2;
const DN_IO_RESPONSE_TIMEOUT: u8 = 3;

impl DnIoConfig {
    fn decode(&self) -> Result<IoChannelConfig, i32> {
        if self.flags & !DN_IO_FLAGS_MASK != 0 {
            return Err(DN_INVALID);
        }
        let acknowledged = self.flags & DN_IO_ACKNOWLEDGED != 0;
        let produce = self.flags & DN_IO_PRODUCE != 0;
        let mode = match kind(self.mode)? {
            IoKind::Poll => IoMode::Poll,
            IoKind::BitStrobe => IoMode::BitStrobe,
            IoKind::MulticastPoll => IoMode::MulticastPoll {
                group: mac(self.multicast_group)?,
            },
            IoKind::ChangeOfState => IoMode::ChangeOfState {
                acknowledged,
                produce,
            },
            IoKind::Cyclic => IoMode::Cyclic {
                acknowledged,
                produce,
            },
        };
        Ok(IoChannelConfig {
            remote: mac(self.remote)?,
            mode,
            input_size: self.input_size,
            output_size: self.output_size,
            interval_ms: self.interval_ms,
            inhibit_ms: self.inhibit_ms,
            reply_timeout_ms: self.reply_timeout_ms,
            input_watchdog_ms: self.input_watchdog_ms,
            ack_retries: self.ack_retries,
        })
    }
}

#[repr(C)]
#[derive(Default)]
pub struct DnScannerResult {
    length: u16,
    general: u8,
    additional: u8,
}

fn status(err: ScannerError) -> i32 {
    match err {
        ScannerError::Full => DN_HOST_FULL,
        ScannerError::Duplicate => DN_HOST_DUPLICATE,
        ScannerError::Unknown => DN_HOST_UNKNOWN,
        ScannerError::Invalid => DN_INVALID,
        ScannerError::Busy => DN_BUSY,
        ScannerError::Offline => DN_STATE,
        ScannerError::TooSmall => DN_TOO_SMALL,
        ScannerError::Io(e) => match e {
            IoError::Full => DN_HOST_FULL,
            IoError::Conflict => DN_CONFLICT,
            IoError::Unknown => DN_HOST_UNKNOWN,
            IoError::Busy => DN_BUSY,
            IoError::InvalidSize | IoError::InvalidConfig => DN_INVALID,
        },
        ScannerError::Protocol(error) => DnSessionResult::client_status(error),
    }
}

unsafe fn engine(
    s: *mut DnScannerStorage,
    call: impl FnOnce(&mut Engine) -> Result<(), i32>,
) -> i32 {
    if !valid(s) {
        return DN_INVALID;
    }
    let slot = s.cast::<ScannerSlot>();
    if unsafe { (&raw const (*slot).marker).read() } != LIVE {
        return DN_STATE;
    }
    call(unsafe { (*slot).engine.assume_init_mut() }).map_or_else(|e| e, |()| DN_OK)
}

unsafe fn input<'a>(p: *const u8, len: u16) -> Result<&'a [u8], i32> {
    unsafe { read_input_slice(p, usize::from(len)) }
}

unsafe fn output<'a>(p: *mut u8, len: u16) -> Result<&'a mut [u8], i32> {
    unsafe { write_output_slice(p, usize::from(len)) }
}

/// # Safety
/// Zero-initialized aligned storage and serialized access per `include/devicenet_host.h`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_init(s: *mut DnScannerStorage, bytes: usize, local: u8) -> i32 {
    if !valid(s) || bytes < CAPACITY {
        return DN_INVALID;
    }
    let Ok(local) = mac(local) else {
        return DN_INVALID;
    };
    let slot = s.cast::<ScannerSlot>();
    if unsafe { (&raw const (*slot).marker).read() } != 0 {
        return DN_STATE;
    }
    Scanner::init_in_place(unsafe { &mut (*slot).engine }, local);
    unsafe { (&raw mut (*slot).marker).write(LIVE) };
    DN_OK
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_deinit(s: *mut DnScannerStorage) -> i32 {
    if !valid(s) {
        return DN_INVALID;
    }
    let slot = s.cast::<ScannerSlot>();
    if unsafe { (&raw const (*slot).marker).read() } != LIVE {
        return DN_STATE;
    }
    unsafe {
        (*slot).engine.assume_init_drop();
        (&raw mut (*slot).marker).write(0);
    }
    DN_OK
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_link(s: *mut DnScannerStorage, online: u8) -> i32 {
    if online > 1 {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            e.set_link_online(online != 0);
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_add(
    s: *mut DnScannerStorage,
    remote: u8,
    retry_ms: u32,
    heartbeat_ms: u16,
) -> i32 {
    unsafe {
        engine(s, |e| {
            e.add(
                mac(remote)?,
                PeerConfig {
                    retry_ms,
                    heartbeat_ms,
                },
            )
            .map_err(status)
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_remove(s: *mut DnScannerStorage, remote: u8) -> i32 {
    unsafe { engine(s, |e| e.remove(mac(remote)?).map_err(status)) }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_status(
    s: *mut DnScannerStorage,
    remote: u8,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            out.write(match e.status(mac(remote)?).ok_or(DN_HOST_UNKNOWN)? {
                PeerStatus::Offline => DN_PEER_OFFLINE,
                PeerStatus::Discovering => DN_PEER_DISCOVERING,
                PeerStatus::Allocating => DN_PEER_ALLOCATING,
                PeerStatus::Configuring => DN_PEER_CONFIGURING,
                PeerStatus::OnlineGroup2 => DN_PEER_GROUP2_ONLINE,
                PeerStatus::OnlineUcmm => DN_PEER_UCMM_ONLINE,
                PeerStatus::Recovering => DN_PEER_RECOVERING,
                PeerStatus::Removing => DN_PEER_REMOVING,
            });
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `cfg` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_configure_io(
    s: *mut DnScannerStorage,
    cfg: *const DnIoConfig,
) -> i32 {
    if !valid(cfg) {
        return DN_INVALID;
    }
    unsafe { engine(s, |e| e.configure_io((*cfg).decode()?).map_err(status)) }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_io_status(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    out: *mut u8,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            out.write(
                match e
                    .io_status(mac(remote)?, kind(mode)?)
                    .ok_or(DN_HOST_UNKNOWN)?
                {
                    IoStatus::Active => DN_IO_ACTIVE,
                    IoStatus::Suspended => DN_IO_SUSPENDED,
                    IoStatus::TimedOut(IoFault::InputTimeout) => DN_IO_INPUT_TIMEOUT,
                    IoStatus::TimedOut(IoFault::ResponseTimeout) => DN_IO_RESPONSE_TIMEOUT,
                },
            );
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_write_output(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *const u8,
    len: u16,
) -> i32 {
    unsafe {
        engine(s, |e| {
            e.write_output(mac(remote)?, kind(mode)?, input(data, len)?)
                .map_err(status)
        })
    }
}

/// # Safety
/// Storage and `written` must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_read_input(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *mut u8,
    len: u16,
    written: *mut u16,
) -> i32 {
    if !valid(written) {
        return DN_INVALID;
    }
    unsafe {
        written.write(0);
        engine(s, |e| {
            let bytes = e.input(mac(remote)?, kind(mode)?).ok_or(DN_EMPTY)?;
            let dest = output(data, len)?
                .get_mut(..bytes.len())
                .ok_or(DN_TOO_SMALL)?;
            dest.copy_from_slice(bytes);
            written.write(bytes.len() as u16);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `request` must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_explicit(
    s: *mut DnScannerStorage,
    remote: u8,
    request: *const DnRequest,
    data: *const u8,
    len: u16,
) -> i32 {
    if !valid(request) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            let r = &*request;
            let attribute = match r.has_attribute {
                0 => None,
                1 => Some(r.attribute_id),
                _ => return Err(DN_INVALID),
            };
            let req = Request {
                service: r.service,
                path: ObjectPath {
                    class: r.class_id,
                    instance: r.instance_id,
                    attribute,
                },
                data: input(data, len)?,
            };
            e.explicit(mac(remote)?, req).map_err(status)
        })
    }
}

/// # Safety
/// Storage and `out_len` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_peek_response_len(
    s: *mut DnScannerStorage,
    remote: u8,
    out_len: *mut u16,
) -> i32 {
    if !valid(out_len) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            let remote = mac(remote)?;
            if e.status(remote).is_none() {
                return Err(DN_HOST_UNKNOWN);
            }
            let len = e.peek_response_len(remote).ok_or(DN_EMPTY)?;
            out_len.write(len as u16);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_take_response(
    s: *mut DnScannerStorage,
    remote: u8,
    data: *mut u8,
    len: u16,
    out: *mut DnScannerResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        out.write(DnScannerResult::default());
        engine(s, |e| {
            let remote = mac(remote)?;
            match e.take_response(remote, output(data, len)?) {
                Ok(Some(n)) => {
                    (*out).length = n as u16;
                    Ok(())
                }
                Ok(None) => Err(DN_EMPTY),
                Err(ScannerError::TooSmall) => {
                    (*out).length = e.peek_response_len(remote).unwrap_or(0) as u16;
                    Err(DN_TOO_SMALL)
                }
                Err(error) => {
                    if let ScannerError::Protocol(ClientError::Remote {
                        general,
                        additional,
                    }) = error
                    {
                        (*out).general = general;
                        (*out).additional = additional;
                    }
                    Err(status(error))
                }
            }
        })
    }
}

/// # Safety
/// Storage and `frame` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_on_frame(
    s: *mut DnScannerStorage,
    frame: *const DnCanFrame,
) -> i32 {
    unsafe {
        engine(s, |e| {
            let frame = DnCanFrame::read_from(frame)?;
            e.on_frame(&frame).map_err(|_| DN_BUSY)
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_on_time(s: *mut DnScannerStorage, now: u64) -> i32 {
    unsafe {
        engine(s, |e| {
            e.on_time(now);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_next_deadline(s: *mut DnScannerStorage, out: *mut u64) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            out.write(e.next_deadline().ok_or(DN_EMPTY)?);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_last_error(
    s: *mut DnScannerStorage,
    remote: u8,
    out: *mut DnScannerResult,
) -> i32 {
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        out.write(DnScannerResult::default());
        engine(s, |e| {
            let remote = mac(remote)?;
            if e.status(remote).is_none() {
                return Err(DN_HOST_UNKNOWN);
            }
            let error = e.last_error(remote).ok_or(DN_EMPTY)?;
            if let ClientError::Remote {
                general,
                additional,
            } = error
            {
                (*out).general = general;
                (*out).additional = additional;
            }
            Err(status(ScannerError::Protocol(error)))
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_start_network(
    s: *mut DnScannerStorage,
    vendor: u16,
    serial: u32,
) -> i32 {
    unsafe {
        engine(s, |e| {
            e.start_network(vendor, serial);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_network_state(s: *mut DnScannerStorage, out: *mut u8) -> i32 {
    use devicenet_core::NetworkState;
    if !valid(out) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            out.write(match e.network_state().ok_or(DN_EMPTY)? {
                NetworkState::AwaitingIdentity => DN_NET_AWAITING_IDENTITY,
                NetworkState::Checking => DN_NET_CHECKING,
                NetworkState::Online => DN_NET_ONLINE,
                NetworkState::CommunicationFault => DN_NET_FAULT,
            });
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_bus_off(s: *mut DnScannerStorage) -> i32 {
    unsafe {
        engine(s, |e| {
            e.bus_off();
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_reset_network(s: *mut DnScannerStorage) -> i32 {
    unsafe {
        engine(s, |e| {
            e.reset_network();
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_configure_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    produced: u16,
    consumed: u16,
) -> i32 {
    unsafe {
        engine(s, |e| {
            e.configure_ack_sizes(mac(remote)?, kind(mode)?, produced, consumed)
                .map_err(status)
        })
    }
}

/// # Safety
/// Storage must be live; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_write_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *const u8,
    len: u16,
) -> i32 {
    unsafe {
        engine(s, |e| {
            e.write_ack(mac(remote)?, kind(mode)?, input(data, len)?)
                .map_err(status)
        })
    }
}

/// # Safety
/// Storage and `written` must be valid and disjoint; `data` may be NULL if `len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_read_ack(
    s: *mut DnScannerStorage,
    remote: u8,
    mode: u8,
    data: *mut u8,
    len: u16,
    written: *mut u16,
) -> i32 {
    if !valid(written) {
        return DN_INVALID;
    }
    unsafe {
        written.write(0);
        engine(s, |e| {
            let bytes = e.ack_input(mac(remote)?, kind(mode)?).ok_or(DN_EMPTY)?;
            output(data, len)?
                .get_mut(..bytes.len())
                .ok_or(DN_TOO_SMALL)?
                .copy_from_slice(bytes);
            written.write(bytes.len() as u16);
            Ok(())
        })
    }
}

/// # Safety
/// Storage and `out` must be valid and disjoint; `token` may be NULL if the caller does not
/// track transmission completion tokens.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_pending_tx(
    s: *mut DnScannerStorage,
    out: *mut DnCanFrame,
    token: *mut u32,
) -> i32 {
    if !valid(out) || (!token.is_null() && !valid(token)) {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            let (id, frame) = e.pending_transmission().ok_or(DN_EMPTY)?;
            out.write(frame.into());
            if !token.is_null() {
                token.write(id);
            }
            Ok(())
        })
    }
}

/// # Safety
/// Storage must be live and serialized.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_tx_complete(
    s: *mut DnScannerStorage,
    token: u32,
    sent: u8,
) -> i32 {
    if sent > 1 {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |e| {
            if e.complete_transmission(token, sent != 0) {
                Ok(())
            } else {
                Err(DN_STATE)
            }
        })
    }
}

#[repr(C)]
pub struct DnScannerIdentity {
    serial_number: u32,
    vendor_id: u16,
    device_type: u16,
    product_code: u16,
    major_revision: u8,
    minor_revision: u8,
}

/// # Safety
/// Storage and `identity` must be valid and disjoint; `name` may be NULL if `name_len == 0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dn_scanner_set_identity(
    s: *mut DnScannerStorage,
    identity: *const DnScannerIdentity,
    name: *const u8,
    name_len: u8,
) -> i32 {
    use devicenet_core::protocol::identity_status;
    use devicenet_host::local::LocalIdentity;
    if !valid(identity) || usize::from(name_len) > identity_status::MAX_PRODUCT_NAME_LEN {
        return DN_INVALID;
    }
    unsafe {
        engine(s, |scanner| {
            let c = &*identity;
            let identity = LocalIdentity {
                serial_number: c.serial_number,
                vendor_id: c.vendor_id,
                device_type: c.device_type,
                product_code: c.product_code,
                major_revision: c.major_revision,
                minor_revision: c.minor_revision,
            };
            let name =
                core::str::from_utf8(input(name, u16::from(name_len))?).map_err(|_| DN_INVALID)?;
            scanner.configure_local(identity, name).map_err(status)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_slot_fits_10k_and_tagged_tx_and_peek_len_work() {
        assert!(mem::size_of::<ScannerSlot>() <= CAPACITY);
        assert!(mem::align_of::<ScannerSlot>() <= mem::align_of::<DnScannerStorage>());

        let mut storage = DnScannerStorage {
            bytes: [0; CAPACITY],
        };
        let mut frame = DnCanFrame {
            id: 0,
            len: 0,
            data: [0; 8],
        };
        let mut token = 0u32;
        let mut len = 0u16;
        unsafe {
            assert_eq!(dn_scanner_init(&mut storage, CAPACITY, 1), DN_OK);
            assert_eq!(
                dn_scanner_start_network(&mut storage, 0x1234, 0x5678_9abc),
                DN_OK
            );
            assert_eq!(
                dn_scanner_pending_tx(&mut storage, &mut frame, &mut token),
                DN_OK
            );
            assert_eq!(dn_scanner_add(&mut storage, 2, 100, 500), DN_OK);
            assert_eq!(
                dn_scanner_peek_response_len(&mut storage, 2, &mut len),
                DN_EMPTY
            );
            assert_eq!(
                dn_scanner_peek_response_len(&mut storage, 3, &mut len),
                DN_HOST_UNKNOWN
            );
            // Reset network retires old token
            assert_eq!(dn_scanner_reset_network(&mut storage), DN_OK);
            assert_eq!(dn_scanner_tx_complete(&mut storage, token, 1), DN_STATE);
            assert_eq!(dn_scanner_deinit(&mut storage), DN_OK);
        }
    }
}
