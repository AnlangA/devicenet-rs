//! Predefined Bit-Strobe command handling (`DeviceNet` Vol. 3 Ed. 1.16 §3-10).

use devicenet_core::protocol::{attr, can_id, class_id};
use devicenet_core::{CanFrame, IoMapping, MacId, ObjectDictionary, Request};

pub(crate) fn strobe_response<D: ObjectDictionary>(
    dictionary: &mut D,
    mapping: IoMapping,
    local: MacId,
    payload: Option<&[u8; can_id::MAX_DLC]>,
) -> Option<CanFrame> {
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
    let mut image = [0u8; can_id::MAX_DLC];
    let produced_len = mapping.produced.map_or(0, |ep| usize::from(ep.size()));
    let input = image.get_mut(..produced_len)?;
    if valid && let Some(produced) = mapping.produced {
        let request = Request::get_attribute(
            class_id::ASSEMBLY,
            produced.instance(),
            attr::assembly::DATA,
        );
        valid = dictionary.dispatch(request, input) == Ok(input.len());
    }
    let data: &[u8] = if valid { input } else { &[] };
    CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), data).ok()
}
