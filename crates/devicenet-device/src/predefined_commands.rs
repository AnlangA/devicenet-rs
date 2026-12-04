//! Predefined Bit-Strobe command handling (`DeviceNet` Vol. 3 Ed. 1.16 §3-10).

use crate::PollConfig;
use devicenet_core::protocol::{attr, can_id, class_id, service};
use devicenet_core::{CanFrame, MacId, ObjectDictionary, ObjectPath, Request};

pub(crate) fn strobe_response<D: ObjectDictionary>(
    dictionary: &mut D,
    config: PollConfig,
    local: MacId,
    payload: Option<&[u8; can_id::MAX_DLC]>,
) -> Option<CanFrame> {
    let assembly = |instance| ObjectPath {
        class: class_id::ASSEMBLY,
        instance,
        attribute: Some(attr::assembly::DATA),
    };
    // The configured output Assembly consumes either no data (trigger only)
    // or one byte representing just this node's bit. Idle holds the last output.
    let mut valid = true;
    if let Some(bytes) = payload
        && config.output_size == 1
    {
        let address = usize::from(local.get());
        if let Some(&byte) = bytes.get(address / 8) {
            let bit = (byte >> (address % 8)) & 1;
            let request = Request {
                service: service::SET_ATTRIBUTE_SINGLE,
                path: assembly(config.output_instance),
                data: &[bit],
            };
            valid = dictionary.dispatch(request, &mut []) == Ok(0);
        } else {
            valid = false;
        }
    }
    if valid && payload.is_some() {
        dictionary.io_data_received();
    }
    let mut image = [0; can_id::MAX_DLC];
    let input = image.get_mut(..usize::from(config.input_size))?;
    if valid && !input.is_empty() {
        let request = Request {
            service: service::GET_ATTRIBUTE_SINGLE,
            path: assembly(config.input_instance),
            data: &[],
        };
        valid = dictionary.dispatch(request, input) == Ok(input.len());
    }
    let data = if valid { &input[..] } else { &[] };
    CanFrame::new(
        can_id::GROUP1_BIT_STROBE_BASE | u16::from(local.get()),
        data,
    )
    .ok()
}
