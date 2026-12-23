//! Predefined Bit-Strobe command handling (`DeviceNet` Vol. 3 Ed. 1.16 §3-10).

use crate::predefined::ServerClass;
use devicenet_core::protocol::{attr, can_id, class_id};
use devicenet_core::{CanFrame, IoMapping, MacId, ObjectDictionary, Request};

pub(crate) fn strobe_response<D: ObjectDictionary>(
    dictionary: &mut D,
    mapping: IoMapping,
    local: MacId,
    payload: Option<&[u8; can_id::MAX_DLC]>,
    class: ServerClass,
) -> Option<CanFrame> {
    // Class 2 responds with a pre-command snapshot independently of the
    // application's acceptance of the output bit (Vol. 1 §3-4.5.3.2).
    let early =
        (class == ServerClass::Immediate).then(|| sample_response(dictionary, mapping, local));
    // The configured output Assembly consumes either no data (trigger only)
    // or one byte representing just this node's bit. Idle holds the last output.
    let mut valid = true;
    if let Some(bytes) = payload
        && let Some(consumed) = mapping.consumed
        && consumed.size() == 1
    {
        let address = usize::from(local.get());
        if let Some(&byte) = bytes.get(address / 8) {
            let bit = [(byte >> (address % 8)) & 1];
            let request = Request::set_attribute(
                class_id::ASSEMBLY,
                consumed.instance(),
                attr::assembly::DATA,
                &bit,
            );
            valid = dictionary.dispatch(request, &mut []) == Ok(0);
        } else {
            valid = false;
        }
    }
    if valid && payload.is_some() {
        dictionary.io_data_received();
    }
    if let Some(response) = early {
        return response;
    }
    if !valid {
        return CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), &[]).ok();
    }
    sample_response(dictionary, mapping, local)
}

fn sample_response(
    dictionary: &mut impl ObjectDictionary,
    mapping: IoMapping,
    local: MacId,
) -> Option<CanFrame> {
    let mut image = [0u8; can_id::MAX_DLC];
    let produced_len = mapping.produced.map_or(0, |ep| usize::from(ep.size()));
    let input = image.get_mut(..produced_len)?;
    if let Some(produced) = mapping.produced {
        let request = Request::get_attribute(
            class_id::ASSEMBLY,
            produced.instance(),
            attr::assembly::DATA,
        );
        if dictionary.dispatch(request, input) != Ok(input.len()) {
            return CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), &[]).ok();
        }
    }
    CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), input).ok()
}
