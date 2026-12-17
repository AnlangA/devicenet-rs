//! Manufacturing identity and device-specific exception masks for flow controllers.

use core::fmt;
use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use devicenet_core::Identity;

use crate::protocol;

/// Manufacturing fields for the CIP Identity object (`0x01/1`).
///
/// `DEVICE_TYPE` fixes the product type at compile time. The MFC and EMFC
/// crates provide aliases with the appropriate device type. The remaining
/// fields come from the product configuration and are copied verbatim.
///
/// # Examples
///
/// ```
/// use cip_semiconductor_objects::{ProductIdentity, ProfileKind};
/// use devicenet_core::Identity;
///
/// type Meter = ProductIdentity<{ ProfileKind::Mfc.device_type() }>;
/// let product = Meter {
///     vendor_id: 0x1234,
///     product_code: 12,
///     major_revision: 2,
///     minor_revision: 1,
///     serial_number: 45,
/// };
/// let identity: Identity = product.into();
/// assert_eq!(identity.device_type, 0x1a);
/// assert_eq!(identity.serial_number, 45);
/// ```
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ProductIdentity<const DEVICE_TYPE: u16> {
    /// ODVA-assigned Vendor ID.
    pub vendor_id: u16,
    /// Vendor-assigned Product Code.
    pub product_code: u16,
    /// Major revision byte.
    pub major_revision: u8,
    /// Minor revision byte.
    pub minor_revision: u8,
    /// Device serial number.
    pub serial_number: u32,
}

impl<const DEVICE_TYPE: u16> ProductIdentity<DEVICE_TYPE> {
    /// Converts these manufacturing fields into an [`Identity`] with the selected device type.
    #[must_use]
    pub const fn into_identity(self) -> Identity {
        Identity {
            vendor_id: self.vendor_id,
            device_type: DEVICE_TYPE,
            product_code: self.product_code,
            major_revision: self.major_revision,
            minor_revision: self.minor_revision,
            serial_number: self.serial_number,
        }
    }
}

impl<const DEVICE_TYPE: u16> From<ProductIdentity<DEVICE_TYPE>> for Identity {
    fn from(product: ProductIdentity<DEVICE_TYPE>) -> Self {
        product.into_identity()
    }
}

protocol::define_u8_bitflags! {
    /// MFC device exception detail byte (CIP Vol. 1 Ed. 3.37 Table 6-29.10).
    pub struct MfcDeviceException {
        /// Bit `0` (`0x01`): S-Analog Sensor reading not valid (Warning Detail only; always `0` in Alarm).
        const READING_NOT_VALID = 0x01;
        /// Bit `1` (`0x02`): S-Analog Sensor flow below low threshold.
        const FLOW_LOW = 0x02;
        /// Bit `2` (`0x04`): S-Analog Sensor flow above high threshold.
        const FLOW_HIGH = 0x04;
        /// Bit `3` (`0x08`): S-Single-Stage Controller flow control error band exceeded.
        const FLOW_CONTROL = 0x08;
        /// Bit `4` (`0x10`): S-Analog Actuator valve position below low threshold.
        const VALVE_LOW = 0x10;
        /// Bit `5` (`0x20`): S-Analog Actuator valve position above high threshold.
        const VALVE_HIGH = 0x20;
    }
}

protocol::define_u8_bitflags! {
    /// EMFC Device Exception Detail Byte 0 bitflags (CIP Vol. 1 Ed. 3.37 §6-39.9.1 Table 6-39.10).
    pub struct EmfcDeviceException0 {
        /// Bit `0` (`0x01`): Flow sensor (`0x31/1`) reading not valid (Warning Detail only; always `0` in Alarm).
        const FLOW_NOT_READING_VALID = 0x01;
        /// Bit `1` (`0x02`): Flow sensor (`0x31/1`) reading below low threshold.
        const FLOW_LOW = 0x02;
        /// Bit `2` (`0x04`): Flow sensor (`0x31/1`) reading above high threshold.
        const FLOW_HIGH = 0x04;
        /// Bit `3` (`0x08`): S-Single-Stage Controller (`0x33/1`) flow control error band exceeded.
        const FLOW_CONTROL = 0x08;
        /// Bit `4` (`0x10`): Control valve actuator (`0x32/1`) below low threshold.
        const VALVE_LOW = 0x10;
        /// Bit `5` (`0x20`): Control valve actuator (`0x32/1`) above high threshold.
        const VALVE_HIGH = 0x20;
    }
}

protocol::define_u8_bitflags! {
    /// EMFC Device Exception Detail Byte 1 bitflags (CIP Vol. 1 Ed. 3.37 §6-39.9.1 Table 6-39.10).
    pub struct EmfcDeviceException1 {
        /// Bit `0` (`0x01`): Upstream pressure sensor (`0x31/2`) reading below low threshold.
        const PRESSURE_LOW = 0x01;
        /// Bit `1` (`0x02`): Upstream pressure sensor (`0x31/2`) reading above high threshold.
        const PRESSURE_HIGH = 0x02;
        /// Bit `2` (`0x04`): Upstream gas temperature sensor (`0x31/3`) reading below low threshold.
        const TEMP_LOW = 0x04;
        /// Bit `3` (`0x08`): Upstream gas temperature sensor (`0x31/3`) reading above high threshold.
        const TEMP_HIGH = 0x08;
        /// Bit `4` (`0x10`): Upstream pressure sensor (`0x31/2`) reading invalid (Warning only; `0` in Alarm).
        const PRESSURE_NOT_READING_VALID = 0x10;
        /// Bit `5` (`0x20`): Upstream temperature sensor (`0x31/3`) reading invalid (Warning only; `0` in Alarm).
        const TEMP_NOT_READING_VALID = 0x20;
    }
}
