//! CIP `Multiple_Service_Packet` (`0x0A`) implementation for Message Router (`0x02/1`)
//! (CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10; `DeviceNet` Vol. 3 Ed. 1.16 §10-3).

use crate::builtin_objects::{DispatchOrigin, MspStage};
use crate::device::DeviceCore;
use crate::persistence::NonvolatileStore;
use devicenet_core::protocol::service;
use devicenet_core::{CipError, ExplicitError, ObjectDictionary, ObjectPath, Request};

const MSP_MIN_EMBEDDED_REPLY_BYTES: usize = 4;

impl<D: ObjectDictionary, S: NonvolatileStore, const IO_CAP: usize> DeviceCore<D, S, IO_CAP> {
    /// Executes CIP `Multiple_Service_Packet` (`0x0A`, CIP Vol. 1 Ed. 3.37 §5A-3, Appendix A-4.10).
    ///
    /// Reserve a status header for every service before dispatch (§A-4.10.1, items 4–7).
    /// Once those fit, an oversized individual reply is an embedded failure. It cannot
    /// cancel previously executed writes or suppress the remaining requests.
    pub(crate) fn multiple_service_packet(
        &mut self,
        exp_cap: u16,
        request: Request<'_>,
        output: &mut [u8],
        origin: DispatchOrigin,
    ) -> Result<usize, ExplicitError> {
        let mut stage = MspStage::default();
        // Offsets are UINTs, even when a local caller supplies a larger slice.
        let capacity = output.len().min(usize::from(u16::MAX));
        let output = output
            .get_mut(..capacity)
            .ok_or(CipError::ReplyDataTooLarge)?;
        let data = request.data;
        let (count, header_len) = validate_msp_request(data)?;

        let min_reply_len = usize::from(count)
            .checked_mul(MSP_MIN_EMBEDDED_REPLY_BYTES)
            .and_then(|n| header_len.checked_add(n))
            .ok_or(CipError::ReplyDataTooLarge)?;
        if output.len() < min_reply_len {
            return Err(CipError::ReplyDataTooLarge.into());
        }
        write_u16_le(output, 0, count)?;
        let count = usize::from(count);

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

            let offset = u16::try_from(cursor).map_err(|_overflow| CipError::ReplyDataTooLarge)?;
            write_u16_le(output, 2 + i * 2, offset)?;

            let reserved_tail = (count - 1 - i) * MSP_MIN_EMBEDDED_REPLY_BYTES;
            let limit = output.len() - reserved_tail;
            let reply = output
                .get_mut(cursor..limit)
                .ok_or(CipError::ReplyDataTooLarge)?;
            let (header, payload) = reply
                .split_first_chunk_mut::<MSP_MIN_EMBEDDED_REPLY_BYTES>()
                .ok_or(CipError::ReplyDataTooLarge)?;
            let (&svc, args) = sub_slice.split_first().ok_or(CipError::InvalidParameter)?;
            let reply_svc = svc | service::REPLY_BIT;
            let len = match self
                .dispatch_embedded_subrequest(exp_cap, svc, args, payload, origin, &mut stage)
            {
                Ok(len) => {
                    // dispatch_request_with_stage has checked the returned length.
                    *header = [reply_svc, 0, 0, 0];
                    len
                }
                Err(err) => {
                    any_failed = true;
                    write_embedded_error(header, payload, reply_svc, err)
                }
            };
            cursor += MSP_MIN_EMBEDDED_REPLY_BYTES + len;
        }

        self.apply_reply_actions(origin, stage.reset, stage.mac)?;
        if any_failed {
            Err(CipError::EmbeddedServiceError.into())
        } else {
            Ok(cursor)
        }
    }

    fn dispatch_embedded_subrequest(
        &mut self,
        exp_cap: u16,
        sub_svc: u8,
        args: &[u8],
        sub_output: &mut [u8],
        origin: DispatchOrigin,
        stage: &mut MspStage,
    ) -> Result<usize, ExplicitError> {
        // Reject reply-bit services (> 0x7F) and nested Multiple_Service_Packet (0x0A)
        // to keep stack usage strictly O(1).
        if sub_svc & service::REPLY_BIT != 0 || sub_svc == service::MULTIPLE_SERVICE_PACKET {
            return Err(CipError::ServiceNotSupported.into());
        }
        let Some((&path_words, after_size)) = args.split_first() else {
            return Err(CipError::NotEnoughData.into());
        };
        let path_bytes_len = usize::from(path_words) * 2;
        // Table B-1.1 distinguishes a missing size byte (0x13) from
        // an invalid declared Request_Path_Size (0x26) and bad syntax (0x04).
        let (path_bytes, sub_data) = after_size
            .split_at_checked(path_bytes_len)
            .ok_or(CipError::PathSizeInvalid)?;
        let path = ObjectPath::decode_padded_epath(path_bytes).map_err(|err| match err {
            CipError::NotEnoughData | CipError::TooMuchData => CipError::PathSizeInvalid,
            other => other,
        })?;
        let sub_request = Request {
            service: sub_svc,
            path,
            data: sub_data,
        };
        self.dispatch_request_with_stage(exp_cap, sub_request, sub_output, origin, Some(stage))
    }
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*bytes.get(offset..)?.first_chunk()?))
}

fn write_u16_le(bytes: &mut [u8], offset: usize, value: u16) -> Result<(), CipError> {
    let dst = bytes
        .get_mut(offset..)
        .and_then(<[u8]>::first_chunk_mut::<2>)
        .ok_or(CipError::ReplyDataTooLarge)?;
    *dst = value.to_le_bytes();
    Ok(())
}

/// Validates a `Multiple_Service_Packet` request header and offset table
/// (CIP Vol. 1 Ed. 3.37 Table A-4.17), returning `(service_count, header_len)`.
fn validate_msp_request(data: &[u8]) -> Result<(u16, usize), CipError> {
    let count = read_u16_le(data, 0).ok_or(CipError::NotEnoughData)?;
    if count == 0 {
        return Err(CipError::InvalidParameter);
    }
    let header_len = usize::from(count)
        .checked_mul(2)
        .and_then(|n| n.checked_add(2))
        .ok_or(CipError::NotEnoughData)?;
    if data.len() < header_len {
        return Err(CipError::NotEnoughData);
    }
    let mut prev_offset = 0usize;
    for i in 0..usize::from(count) {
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

// Table A-4.18: additional status is an integral number of UINTs. If the
// optional word does not fit, the reserved header still conveys status 0x11.
fn write_embedded_error(
    header: &mut [u8; MSP_MIN_EMBEDDED_REPLY_BYTES],
    payload: &mut [u8],
    reply_svc: u8,
    err: ExplicitError,
) -> usize {
    let general = match err.additional() {
        None => err.general_status(),
        Some(add) => {
            if let Some(word) = payload.first_chunk_mut::<2>() {
                *word = u16::from(add).to_le_bytes();
                *header = [reply_svc, 0, err.general_status(), 1];
                return 2;
            }
            CipError::ReplyDataTooLarge.as_u8()
        }
    };
    *header = [reply_svc, 0, general, 0];
    0
}
