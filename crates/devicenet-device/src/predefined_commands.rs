//! Predefined Bit-Strobe command handling (DeviceNet Vol. 3 Ed. 1.16 §3-10).

#[cfg(feature = "bit-strobe")]
use crate::PollConfig;
#[cfg(feature = "bit-strobe")]
use devicenet_core::protocol::{attr, can_id, class_id, service};
#[cfg(feature = "bit-strobe")]
use devicenet_core::{CanFrame, MacId, ObjectDictionary, ObjectPath, Request};

#[cfg(feature = "bit-strobe")]
pub(crate) fn strobe_response<D: ObjectDictionary>(
    dictionary: &mut D,
    config: PollConfig,
    local: MacId,
    bytes: &[u8],
) -> CanFrame {
    let assembly = |instance| ObjectPath {
        class: class_id::ASSEMBLY,
        instance,
        attribute: Some(attr::assembly::DATA),
    };
    // The configured output Assembly consumes either no data (trigger only)
    // or one byte representing just this node's bit. Idle holds the last output.
    let mut valid = true;
    if !bytes.is_empty() && config.output_size == 1 {
        let address = usize::from(local.get());
        let bit = (bytes[address / 8] >> (address % 8)) & 1;
        let request = Request {
            service: service::SET_ATTRIBUTE_SINGLE,
            path: assembly(config.output_instance),
            data: &[bit],
        };
        valid = dictionary.dispatch(request, &mut []) == Ok(0);
    }
    if valid && !bytes.is_empty() {
        dictionary.io_data_received();
    }
    let mut image = [0; can_id::MAX_DLC];
    let input = &mut image[..usize::from(config.input_size)];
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
    .expect("valid Bit-Strobe response")
}
