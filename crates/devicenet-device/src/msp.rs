//! CIP `Multiple_Service_Packet` (`0x0A`) implementation for Message Router (`0x02/1`)
//! (CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10; `DeviceNet` Vol. 3 Ed. 1.16 §10-3).

use crate::builtin_objects::{DispatchOrigin, MspStage};
use crate::device::DeviceCore;
#[cfg(any(feature = "group2-only", feature = "ucmm"))]
use crate::device::PortReplyAction;
use crate::persistence::{BUS_OFF_INTERRUPT, DEVICENET_BAUD, DEVICENET_MAC, NonvolatileStore};
use devicenet_core::protocol::{class_id, service};
use devicenet_core::{CipError, ExplicitError, ObjectDictionary, ObjectPath, Request};

const MSP_MIN_EMBEDDED_REPLY_BYTES: usize = 4;

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    /// Executes CIP `Multiple_Service_Packet` (`0x0A`, CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10).
    ///
    /// Encodes all embedded replies into `output` in sequence. Returns
    /// [`CipError::EmbeddedServiceError`] (`0x1E`) if any embedded service failed while still
    /// encoding every embedded reply into `output`, or [`CipError::ReplyDataTooLarge`] (`0x11`)
    /// if the encoded replies exceed `output`.
    pub(crate) fn multiple_service_packet(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
    ) -> Result<usize, ExplicitError> {
        let mut stage = MspStage::default();
        let (cursor, mut any_failed) =
            self.multiple_service_packet_inner(exp_cap, request, output, origin, &mut stage)?;

        // Commit staged side effects ONLY after the entire MSP response fits in `output`.
        if stage.boi_accessed {
            self.boi_accessed = true;
        }
        if stage.clear_bus_off_counter {
            self.bus_off_counter = 0;
        }

        let mut committed_mac = None;
        if let Some((new_mac, hdr_off)) = stage.mac {
            if let Some(store) = &mut self.store {
                match store.save(DEVICENET_MAC, &[new_mac.get()]) {
                    Ok(()) => committed_mac = Some(new_mac),
                    Err(err) => {
                        patch_embedded_error(output, hdr_off, err);
                        any_failed = true;
                    }
                }
            } else {
                committed_mac = Some(new_mac);
            }
        }
        if let Some((new_baud, hdr_off)) = stage.baud {
            if let Some(store) = &mut self.store {
                match store.save(DEVICENET_BAUD, &[new_baud.as_u8()]) {
                    Ok(()) => self.configured_baud_rate = new_baud,
                    Err(err) => {
                        patch_embedded_error(output, hdr_off, err);
                        any_failed = true;
                    }
                }
            } else {
                self.configured_baud_rate = new_baud;
            }
        }
        if let Some((new_boi, hdr_off)) = stage.boi
            && let Some(store) = &mut self.store
        {
            match store.save(BUS_OFF_INTERRUPT, &[u8::from(new_boi)]) {
                Ok(()) => self.restart_on_bus_off = new_boi,
                Err(err) => {
                    patch_embedded_error(output, hdr_off, err);
                    any_failed = true;
                }
            }
        }

        match origin {
            #[cfg(any(feature = "group2-only", feature = "ucmm"))]
            DispatchOrigin::Wire(port_origin) => {
                self.pending_reply_actions.merge_from(
                    port_origin,
                    PortReplyAction {
                        reset: stage.reset,
                        pending_mac: committed_mac,
                    },
                );
            }
            DispatchOrigin::Local => {
                if let Some(kind) = stage.reset {
                    self.reset_with_core_and_mac(kind, committed_mac)?;
                } else if let Some(new_mac) = committed_mac {
                    self.apply_mac_change_core(new_mac);
                }
            }
        }

        if any_failed {
            Err(CipError::EmbeddedServiceError.into())
        } else {
            Ok(cursor)
        }
    }

    fn multiple_service_packet_inner(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
        stage: &mut MspStage,
    ) -> Result<(usize, bool), ExplicitError> {
        let data = request.data;
        let (count, header_len) = validate_msp_request(data)?;

        let min_reply_len = count
            .checked_mul(MSP_MIN_EMBEDDED_REPLY_BYTES)
            .and_then(|n| header_len.checked_add(n))
            .ok_or(CipError::ReplyDataTooLarge)?;
        if output.len() < min_reply_len {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        let Ok(count_u16) = u16::try_from(count) else {
            return Err(CipError::ReplyDataTooLarge.into());
        };
        write_u16_le(output, 0, count_u16)?;

        let mut cursor = header_len;
        let mut any_failed = false;

        for i in 0..count {
            let sub_start =
                usize::from(read_u16_le(data, 2 + i * 2).ok_or(CipError::InvalidParameter)?);
            let sub_end = if i + 1 < count {
                usize::from(read_u16_le(data, 2 + (i + 1) * 2).ok_or(CipError::InvalidParameter)?)
            } else {
                data.len()
            };
            let sub_slice = data
                .get(sub_start..sub_end)
                .ok_or(CipError::InvalidParameter)?;

            let Ok(cursor_u16) = u16::try_from(cursor) else {
                return Err(CipError::ReplyDataTooLarge.into());
            };
            write_u16_le(output, 2 + i * 2, cursor_u16)?;

            let reserved_tail = (count - 1 - i) * MSP_MIN_EMBEDDED_REPLY_BYTES;
            let reply_limit = output
                .len()
                .checked_sub(reserved_tail)
                .ok_or(CipError::ReplyDataTooLarge)?;
            let data_start = cursor
                .checked_add(MSP_MIN_EMBEDDED_REPLY_BYTES)
                .ok_or(CipError::ReplyDataTooLarge)?;
            if data_start > reply_limit {
                return Err(CipError::ReplyDataTooLarge.into());
            }

            let Some(&sub_svc) = sub_slice.first() else {
                return Err(CipError::InvalidParameter.into());
            };
            let reply_svc = sub_svc | service::REPLY_BIT;
            stage.sub_reply_offset = cursor;
            let sub_out = output
                .get_mut(data_start..reply_limit)
                .ok_or(CipError::ReplyDataTooLarge)?;
            match self
                .dispatch_embedded_subrequest(exp_cap, sub_svc, sub_slice, sub_out, origin, stage)
            {
                Ok(data_len) => {
                    let reply_end = data_start
                        .checked_add(data_len)
                        .ok_or(CipError::ReplyDataTooLarge)?;
                    if reply_end > reply_limit {
                        return Err(CipError::ReplyDataTooLarge.into());
                    }
                    let hdr = output
                        .get_mut(cursor..data_start)
                        .ok_or(CipError::ReplyDataTooLarge)?;
                    hdr.copy_from_slice(&[reply_svc, 0, 0, 0]);
                    cursor = reply_end;
                }
                Err(err) if err.cip_error() == Some(CipError::ReplyDataTooLarge) => {
                    return Err(CipError::ReplyDataTooLarge.into());
                }
                Err(err) => {
                    any_failed = true;
                    cursor = write_embedded_error(output, cursor, reply_limit, reply_svc, err)?;
                }
            }
        }

        Ok((cursor, any_failed))
    }

    fn dispatch_embedded_subrequest(
        &mut self,
        exp_cap: u16,
        sub_svc: u8,
        sub_slice: &[u8],
        sub_output: &mut [u8],
        origin: DispatchOrigin,
        stage: &mut MspStage,
    ) -> Result<usize, ExplicitError> {
        // Reject reply-bit services (> 0x7F) and nested Multiple_Service_Packet (0x0A)
        // to keep stack usage strictly O(1).
        if sub_svc & service::REPLY_BIT != 0 || sub_svc == service::MULTIPLE_SERVICE_PACKET {
            return Err(CipError::ServiceNotSupported.into());
        }
        let Some((_, rest)) = sub_slice.split_first() else {
            return Err(CipError::NotEnoughData.into());
        };
        let Some((&path_words, after_size)) = rest.split_first() else {
            return Err(CipError::NotEnoughData.into());
        };
        let path_bytes_len = usize::from(path_words) * 2;
        let Some((path_bytes, sub_data)) = after_size.split_at_checked(path_bytes_len) else {
            return Err(CipError::NotEnoughData.into());
        };
        let path = ObjectPath::decode_padded_epath(path_bytes)?;
        if path.class == class_id::DEVICENET
            && path.instance == 1
            && matches!(
                sub_svc,
                service::ALLOCATE_MASTER_SLAVE | service::RELEASE_MASTER_SLAVE
            )
        {
            if path.attribute.is_some() {
                return Err(CipError::PathSegmentError.into());
            }
            match origin {
                #[cfg(any(feature = "group2-only", feature = "ucmm"))]
                DispatchOrigin::Wire(port_origin) => {
                    let port = self.explicit_port_for_origin(port_origin);
                    let before = self.io_bindings();
                    let result = self.allocation_service(port, sub_svc, sub_data, sub_output);
                    self.bindings_changed(before);
                    #[cfg(feature = "ucmm")]
                    self.reconcile_ucmm_children();
                    #[cfg(any(feature = "cos", feature = "cyclic"))]
                    self.synchronize_io();
                    return result;
                }
                DispatchOrigin::Local => return Err(CipError::ServiceNotSupported.into()),
            }
        }
        let sub_request = Request {
            service: sub_svc,
            path,
            data: sub_data,
        };
        self.dispatch_request_with_stage(exp_cap, sub_request, sub_output, origin, Some(stage))
    }
}

fn patch_embedded_error(output: &mut [u8], hdr_off: usize, err: CipError) {
    if let Some(status_byte) = output.get_mut(hdr_off + 2) {
        *status_byte = err.as_u8();
    }
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let pair = bytes.get(offset..end)?;
    let [lo, hi] = *pair else {
        return None;
    };
    Some(u16::from_le_bytes([lo, hi]))
}

fn write_u16_le(bytes: &mut [u8], offset: usize, value: u16) -> Result<(), CipError> {
    let end = offset.checked_add(2).ok_or(CipError::ReplyDataTooLarge)?;
    let dst = bytes
        .get_mut(offset..end)
        .ok_or(CipError::ReplyDataTooLarge)?;
    dst.copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// Validates a `Multiple_Service_Packet` request header and offset table
/// (CIP Vol. 1 Ed. 3.37 Table A-4.17), returning `(service_count, header_len)`.
fn validate_msp_request(data: &[u8]) -> Result<(usize, usize), CipError> {
    let count = usize::from(read_u16_le(data, 0).ok_or(CipError::NotEnoughData)?);
    if count == 0 {
        return Err(CipError::InvalidParameter);
    }
    let header_len = count
        .checked_mul(2)
        .and_then(|n| n.checked_add(2))
        .ok_or(CipError::NotEnoughData)?;
    if data.len() < header_len {
        return Err(CipError::NotEnoughData);
    }
    let mut prev_offset = 0usize;
    for i in 0..count {
        let offset = usize::from(read_u16_le(data, 2 + i * 2).ok_or(CipError::NotEnoughData)?);
        if i == 0 {
            if offset != header_len {
                return Err(CipError::InvalidParameter);
            }
            if offset >= data.len() {
                return Err(CipError::NotEnoughData);
            }
        } else if offset <= prev_offset || offset >= data.len() {
            return Err(CipError::InvalidParameter);
        }
        prev_offset = offset;
    }
    Ok((count, header_len))
}

fn write_embedded_error(
    output: &mut [u8],
    cursor: usize,
    reply_limit: usize,
    reply_svc: u8,
    err: ExplicitError,
) -> Result<usize, CipError> {
    let general = err.general_status();
    if let Some(add) = err.additional() {
        let reply_end = cursor
            .checked_add(MSP_MIN_EMBEDDED_REPLY_BYTES + 2)
            .ok_or(CipError::ReplyDataTooLarge)?;
        if reply_end > reply_limit {
            return Err(CipError::ReplyDataTooLarge);
        }
        let slot = output
            .get_mut(cursor..reply_end)
            .ok_or(CipError::ReplyDataTooLarge)?;
        // DeviceNet Vol. 3 Ed. 1.16 §10-3: encode 8-bit DeviceNet additional status as 1 UINT word (zero upper byte).
        slot.copy_from_slice(&[reply_svc, 0, general, 1, add, 0]);
        Ok(reply_end)
    } else {
        let reply_end = cursor
            .checked_add(MSP_MIN_EMBEDDED_REPLY_BYTES)
            .ok_or(CipError::ReplyDataTooLarge)?;
        if reply_end > reply_limit {
            return Err(CipError::ReplyDataTooLarge);
        }
        let slot = output
            .get_mut(cursor..reply_end)
            .ok_or(CipError::ReplyDataTooLarge)?;
        slot.copy_from_slice(&[reply_svc, 0, general, 0]);
        Ok(reply_end)
    }
}
