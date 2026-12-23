//! Predefined Bit-Strobe command handling (`DeviceNet` Vol. 3 Ed. 1.16 §3-10).

use crate::predefined::{ServerClass, sample_input};
use devicenet_core::protocol::can_id;
use devicenet_core::{CanFrame, IoMapping, MacId, ObjectDictionary};

pub(crate) fn strobe_response<D: ObjectDictionary>(
    dictionary: &mut D,
    mapping: IoMapping,
    local: MacId,
    payload: Option<&[u8; can_id::MAX_DLC]>,
    class: ServerClass,
) -> (Option<CanFrame>, bool) {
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
            valid = dictionary
                .write_io_assembly(consumed.instance(), &bit)
                .is_ok();
        } else {
            valid = false;
        }
    }
    if valid && payload.is_some() {
        dictionary.io_data_received();
    }
    if let Some(response) = early {
        return (response, valid);
    }
    if !valid {
        return (
            CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), &[]).ok(),
            false,
        );
    }
    (sample_response(dictionary, mapping, local), true)
}

fn sample_response(
    dictionary: &mut impl ObjectDictionary,
    mapping: IoMapping,
    local: MacId,
) -> Option<CanFrame> {
    let mut image = [0u8; can_id::MAX_DLC];
    let len = sample_input(dictionary, mapping, &mut image);
    let input = image.get(..usize::from(len))?;
    CanFrame::new(can_id::Group1Message::BitStrobe.can_id(local), input).ok()
}
