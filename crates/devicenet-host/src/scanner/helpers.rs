//! Protocol helpers, dynamic UCMM source pool, and channel validation for [`super::Scanner`].

use super::types::{ConfiguredChannel, ScannerError};
use crate::io::{AckSizes, IoChannelConfig, IoKind};
use crate::session::UcmmSession;
use crate::{ClientError, UcmmGroupSpec};
use devicenet_core::protocol::{
    AllocationChoice, alloc_status, attr, can_id::Group2Message, class_id, connection,
    general_status, service, ucmm_status,
};
use devicenet_core::{MacId, ObjectPath, Request};

/// Number of Group 3 source IDs reserved for outgoing scanner dynamic sessions (`0..=3`).
pub(super) const DYNAMIC_GROUP3_SOURCE_COUNT: u8 = 4;
/// Highest Group 3 source ID reserved for outgoing scanner dynamic sessions.
pub(super) const LAST_DYNAMIC_GROUP3_SOURCE: u8 = DYNAMIC_GROUP3_SOURCE_COUNT - 1;
/// Total source IDs (`4` Group 3 + `8` Group 1) reserved for outgoing dynamic sessions (`0..12`).
pub(super) const DYNAMIC_SOURCE_ID_COUNT: u8 = 12;

pub(super) const fn path(class: u16, instance: u16, attribute: Option<u16>) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute,
    }
}

/// Build an outgoing dynamic UCMM originator using the selected producer pool slot.
///
/// Producer IDs reserved for outgoing dynamic sessions: four Group 3 IDs (`0..=3`)
/// followed by eight Group 1 IDs (`4..=11`). `None` falls back to dynamic Group 2.
pub(super) fn open_originator(
    local: MacId,
    remote: MacId,
    source: Option<u8>,
) -> Result<UcmmSession, ClientError> {
    let spec = match source {
        Some(id @ 0..=LAST_DYNAMIC_GROUP3_SOURCE) => UcmmGroupSpec::Group3 { source_id: id },
        Some(id) => UcmmGroupSpec::Group1 {
            source_id: id.saturating_sub(DYNAMIC_GROUP3_SOURCE_COUNT),
        },
        None => UcmmGroupSpec::Group2,
    };
    UcmmSession::open_no_retry(local, remote, spec)
}

pub(super) fn find_free_source(
    first: u8,
    now: u64,
    reusable_at: &[u64; DYNAMIC_SOURCE_ID_COUNT as usize],
    used_mask: u16,
) -> Option<u8> {
    (first..DYNAMIC_SOURCE_ID_COUNT).find(|&id| {
        reusable_at
            .get(usize::from(id))
            .is_some_and(|&ready| ready <= now)
            && (used_mask & (1u16 << id)) == 0
    })
}

pub(super) fn source_cooldown_deadline(now: u64, heartbeat_ms: u16) -> u64 {
    now.saturating_add(
        u64::from(heartbeat_ms).max(u64::from(connection::DEFAULT_EPR_MS))
            * connection::WATCHDOG_MULTIPLIER,
    )
}

pub(super) const fn is_group_unavailable(result: Result<(), ClientError>) -> bool {
    match result {
        Err(ClientError::Remote(err)) => {
            let (general, additional) = err.codes();
            general == general_status::RESOURCE_UNAVAILABLE
                && additional == ucmm_status::UNSUPPORTED_GROUP
        }
        _ => false,
    }
}

pub(super) const fn is_reconcile_conflict(result: Result<(), ClientError>) -> bool {
    match result {
        Err(ClientError::Remote(err)) => {
            let (general, additional) = err.codes();
            general == general_status::ALREADY_IN_REQUESTED_MODE
                && additional == alloc_status::ALREADY_ALLOCATED
        }
        _ => false,
    }
}

pub(super) const fn validate_app_explicit(request: Request<'_>) -> Result<(), ScannerError> {
    // Ownership is controlled by the scanner; application access cannot invalidate it.
    if matches!(
        request.service,
        service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
    ) && request.path.class == class_id::DEVICENET
        || request.service == service::DELETE && request.path.class == class_id::CONNECTION
    {
        return Err(ScannerError::Invalid);
    }
    Ok(())
}

pub(super) fn allocation_choice(
    channels: &[Option<ConfiguredChannel>],
    remote: MacId,
) -> AllocationChoice {
    channels
        .iter()
        .flatten()
        .filter(|c| c.config.remote == remote)
        .fold(AllocationChoice::EMPTY, |choice, c| {
            choice.union(c.config.mode.allocation_choice())
        })
}

pub(super) fn has_multicast_dependents(
    channels: &[Option<ConfiguredChannel>],
    remote: MacId,
) -> bool {
    let anchor_id = Group2Message::MulticastPollCommand.can_id(remote);
    channels.iter().flatten().any(|entry| {
        entry.config.remote != remote
            && entry.config.mode.multicast_consumed_id() == Some(anchor_id)
    })
}

pub(super) fn validate_and_insert_channel(
    channels: &mut [Option<ConfiguredChannel>],
    local: MacId,
    io_cap: usize,
    cfg: IoChannelConfig,
) -> Result<(), ScannerError> {
    if cfg.interval_ms > u32::from(u16::MAX)
        || cfg.inhibit_ms > u32::from(u16::MAX)
        || !cfg.is_valid_for_capacity(local, io_cap)
    {
        return Err(ScannerError::Invalid);
    }
    for old in channels.iter().flatten() {
        if old.config.conflicts(cfg) {
            return Err(ScannerError::Duplicate);
        }
    }
    let slot = channels
        .iter_mut()
        .find(|s| s.is_none())
        .ok_or(ScannerError::Full)?;
    *slot = Some(ConfiguredChannel {
        config: cfg,
        ack_sizes: AckSizes::EMPTY,
    });
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) struct AckSizeLimits {
    pub(super) sizes: AckSizes,
    pub(super) io_cap: usize,
    pub(super) ack_cap: usize,
}

pub(super) fn validate_and_set_ack_sizes(
    channels: &mut [Option<ConfiguredChannel>],
    remote: MacId,
    kind: IoKind,
    req: AckSizeLimits,
) -> Result<(), ScannerError> {
    let entry = channels
        .iter_mut()
        .flatten()
        .find(|c| c.config.remote == remote && c.config.mode.kind() == kind)
        .ok_or(ScannerError::Unknown)?;
    if !entry.config.mode.is_acknowledged()
        || usize::from(req.sizes.produced) > req.ack_cap.min(req.io_cap)
        || usize::from(req.sizes.consumed) > req.ack_cap
    {
        return Err(ScannerError::Invalid);
    }
    entry.ack_sizes = req.sizes;
    Ok(())
}

pub(super) fn next_config_step(
    mac: MacId,
    instance: u16,
    heartbeat_ms: u16,
    step: usize,
    channels: &[Option<ConfiguredChannel>],
) -> Option<(u16, u16, u16)> {
    if step == 0 {
        return Some((
            instance,
            attr::connection::EXPECTED_PACKET_RATE,
            heartbeat_ms,
        ));
    }
    let mut remaining = step - 1;
    for entry in channels.iter().flatten().filter(|c| c.config.remote == mac) {
        let ch = entry.config;
        if let Some(id) = ch.mode.multicast_consumed_id() {
            if remaining == 0 {
                return Some((
                    connection::INSTANCE_MULTICAST_POLL,
                    attr::connection::CONSUMED_CONN_ID,
                    id.raw(),
                ));
            }
            remaining -= 1;
        }
        for &conn_inst in ch.mode.connection_instances() {
            if ch.inhibit_ms != 0 && u16::from(conn_inst) == connection::INSTANCE_COS_CYCLIC {
                if remaining == 0 {
                    return Some((
                        connection::INSTANCE_COS_CYCLIC,
                        attr::connection::PRODUCED_INHIBIT_TIME,
                        u16::try_from(ch.inhibit_ms).ok()?,
                    ));
                }
                remaining -= 1;
            }
            if remaining == 0 {
                return Some((
                    u16::from(conn_inst),
                    attr::connection::EXPECTED_PACKET_RATE,
                    u16::try_from(ch.interval_ms).ok()?,
                ));
            }
            remaining -= 1;
        }
    }
    None
}
