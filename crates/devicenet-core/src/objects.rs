//! CIP object access helpers, explicit Connection codecs, and the Identity class (`0x01`, CIP Vol. 1 Ed. 3.37 §5A-2).

use crate::protocol::{
    ConnectionState, IdentityStatus, WatchdogTimeoutAction, attr, class_id, connection,
    identity_status, service,
};
use crate::{CanId, CipError, Request, ResetKind};

const IDENTITY_GAA_PREFIX_BYTES: usize = 14;
const MAX_PRODUCT_NAME_LEN: usize = identity_status::MAX_PRODUCT_NAME_LEN;

/// Manufacturing identity, shared by the Identity object and Duplicate MAC ID checks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Identity {
    /// Vendor ID (CIP Vol. 1 Table 5A-2.4).
    pub vendor_id: u16,
    /// CIP Device Type code. Instance 1 cannot be an Embedded Component.
    pub device_type: u16,
    /// Nonzero vendor-assigned Product Code.
    pub product_code: u16,
    /// Major revision in `1..=127`.
    pub major_revision: u8,
    /// Nonzero minor revision byte.
    pub minor_revision: u8,
    /// Nonzero device serial number.
    pub serial_number: u32,
}

/// Copies service data into a bounded reply and returns the number of bytes written.
///
/// Leaves bytes after the returned prefix unchanged. If the value does not
/// fit, the whole buffer remains unchanged.
///
/// # Errors
///
/// Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `value`.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, objects::write_value};
/// let mut out = [0xaa; 3];
/// assert_eq!(write_value(&mut out, &0x1234u16.to_le_bytes()), Ok(2));
/// assert_eq!(write_value(&mut out, &[0; 4]), Err(CipError::ReplyDataTooLarge));
/// assert_eq!(out, [0x34, 0x12, 0xaa]);
/// ```
pub fn write_value(output: &mut [u8], value: &[u8]) -> Result<usize, CipError> {
    let dest = output
        .get_mut(..value.len())
        .ok_or(CipError::ReplyDataTooLarge)?;
    dest.copy_from_slice(value);
    Ok(value.len())
}

/// Checks the service and request length for a read-only single attribute.
///
/// # Errors
///
/// Returns [`CipError::TooMuchData`] if a `Get_Attribute_Single` carries data,
/// [`CipError::AttributeNotSettable`] for `Set_Attribute_Single`, or
/// [`CipError::ServiceNotSupported`] for any other service.
pub const fn read_only(request: Request<'_>) -> Result<(), CipError> {
    match request.service {
        service::GET_ATTRIBUTE_SINGLE if request.data.is_empty() => Ok(()),
        service::GET_ATTRIBUTE_SINGLE => Err(CipError::TooMuchData),
        service::SET_ATTRIBUTE_SINGLE => Err(CipError::AttributeNotSettable),
        _ => Err(CipError::ServiceNotSupported),
    }
}

/// Handles standard CIP Instance `0` class attributes `1..=3` (CIP Vol. 1 Ed. 3.37 §4-4.1).
///
/// Supports `Get_Attribute_Single` (`0x0E`) on Revision (`1`), Max Instance (`2`),
/// and Number of Instances (`3`). Only Get is defined here. A class defining
/// Set at class level, e.g. S-Gas Calibration, handles that service separately.
///
/// # Errors
///
/// Returns a [`CipError`] if the service, attribute, payload length, or output capacity is invalid.
pub fn dispatch_class_object(
    revision: u16,
    max_instance: u16,
    num_instances: u16,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    read_class_attributes(
        revision,
        || {
            Ok(crate::InstanceStats {
                max: max_instance,
                count: num_instances,
            })
        },
        request,
        output,
    )
}

pub(crate) fn read_class_attributes(
    revision: u16,
    stats: impl FnOnce() -> Result<crate::InstanceStats, CipError>,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    // Vol. 1 §4-6, Tables 5A-2.13, 5A-3.3 and Vol. 3 Table 5-4.7.
    if request.service != service::GET_ATTRIBUTE_SINGLE {
        return Err(CipError::ServiceNotSupported);
    }
    let Some(id @ attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES) = request.path.attribute else {
        return Err(CipError::AttributeNotSupported);
    };
    read_only(request)?;
    let value = match id {
        attr::CLASS_REVISION => revision,
        attr::CLASS_MAX_INSTANCE => stats()?.max,
        _ => stats()?.count,
    };
    write_value(output, &value.to_le_bytes())
}

/// Read-only snapshot of an active CIP Explicit Connection (`0x05`) instance (CIP Vol. 1 §3-4).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ExplicitConnectionView {
    /// Current CIP Connection state (Attribute `1`).
    pub state: ConnectionState,
    /// Produced CAN identifier (Attribute `4`).
    pub produced_id: CanId,
    /// Consumed CAN identifier (Attribute `5`).
    pub consumed_id: CanId,
    /// Initial communication characteristics byte (Attribute `6`).
    pub initial_comm_char: u8,
    /// Maximum produced explicit body length in bytes (Attribute `7`).
    pub produced_size: u16,
    /// Maximum consumed explicit body length in bytes (Attribute `8`).
    pub consumed_size: u16,
    /// Expected Packet Rate in milliseconds (Attribute `9`).
    pub expected_packet_rate: u16,
    /// Watchdog timeout action (Attribute `12`).
    pub timeout_action: WatchdogTimeoutAction,
}

/// Validated `Set_Attribute_Single` mutation parsed for an Explicit Connection (`0x05`) instance.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ExplicitConnectionWrite {
    /// New Expected Packet Rate in milliseconds (Attribute `9`); echo bytes were written to `output`.
    ExpectedPacketRate(u16),
    /// New Watchdog Timeout Action (Attribute `12`, `AutoDelete` or `DeferredDelete`).
    WatchdogTimeoutAction(WatchdogTimeoutAction),
}

/// Reads an attribute of a CIP Explicit Connection (`0x05`) instance (CIP Vol. 1 §3-4.3).
///
/// # Errors
///
/// Returns [`CipError::ServiceNotSupported`] if `request.service` is not
/// `Get_Attribute_Single`, [`CipError::NotEnoughData`] if the attribute ID is
/// omitted, [`CipError::TooMuchData`] if request data is non-empty,
/// [`CipError::AttributeNotSupported`] for unknown attributes, or
/// [`CipError::ReplyDataTooLarge`] if `output` is too small.
pub fn read_explicit_connection_attr(
    view: &ExplicitConnectionView,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if request.service != service::GET_ATTRIBUTE_SINGLE {
        return Err(CipError::ServiceNotSupported);
    }
    let attr = request.path.attribute.ok_or(CipError::NotEnoughData)?;
    if !request.data.is_empty() {
        return Err(CipError::TooMuchData);
    }
    match attr {
        attr::connection::STATE => write_value(output, &[view.state.as_u8()]),
        attr::connection::INSTANCE_TYPE => write_value(output, &[connection::TYPE_EXPLICIT]),
        attr::connection::TRANSPORT_CLASS_TRIGGER => {
            write_value(output, &[connection::TRANSPORT_EXPLICIT_SERVER])
        }
        attr::connection::PRODUCED_CONN_ID => {
            write_value(output, &view.produced_id.raw().to_le_bytes())
        }
        attr::connection::CONSUMED_CONN_ID => {
            write_value(output, &view.consumed_id.raw().to_le_bytes())
        }
        attr::connection::INITIAL_COMM_CHAR => write_value(output, &[view.initial_comm_char]),
        attr::connection::PRODUCED_CONN_SIZE => {
            write_value(output, &view.produced_size.to_le_bytes())
        }
        attr::connection::CONSUMED_CONN_SIZE => {
            write_value(output, &view.consumed_size.to_le_bytes())
        }
        attr::connection::EXPECTED_PACKET_RATE => {
            write_value(output, &view.expected_packet_rate.to_le_bytes())
        }
        attr::connection::WATCHDOG_TIMEOUT_ACTION => {
            write_value(output, &[view.timeout_action.as_u8()])
        }
        attr::connection::PRODUCED_CONN_PATH_LEN
        | attr::connection::CONSUMED_CONN_PATH_LEN
        | attr::connection::PRODUCED_INHIBIT_TIME => write_value(output, &0u16.to_le_bytes()),
        attr::connection::PRODUCED_CONN_PATH | attr::connection::CONSUMED_CONN_PATH => Ok(0),
        _ => Err(CipError::AttributeNotSupported),
    }
}

/// Validates and parses a `Set_Attribute_Single` request on a CIP Explicit Connection (`0x05`) instance.
///
/// For Attribute `9` (`Expected_Packet_Rate`), echoes the 2-byte value into `output`
/// before returning so callers never commit a write when `output` is too small.
/// The caller selects a live explicit connection before calling this parser.
/// Apply the returned change to that connection only after success.
///
/// # Errors
///
/// Returns a [`CipError`] if the service, attribute, payload length, attribute
/// value, or `output` buffer capacity is invalid.
///
/// # Examples
///
/// ```
/// use devicenet_core::{CipError, Request};
/// use devicenet_core::objects::{ExplicitConnectionWrite, parse_explicit_connection_set};
/// let req = Request::set_attribute(5, 1, 9, &[100, 0]);
/// assert_eq!(parse_explicit_connection_set(req, &mut []), Err(CipError::ReplyDataTooLarge));
/// let mut reply = [0; 2];
/// assert_eq!(parse_explicit_connection_set(req, &mut reply),
///            Ok((2, ExplicitConnectionWrite::ExpectedPacketRate(100))));
/// assert_eq!(reply, [100, 0]);
/// ```
pub fn parse_explicit_connection_set(
    request: Request<'_>,
    output: &mut [u8],
) -> Result<(usize, ExplicitConnectionWrite), CipError> {
    if request.service != service::SET_ATTRIBUTE_SINGLE {
        return Err(CipError::ServiceNotSupported);
    }
    match request.path.attribute.ok_or(CipError::NotEnoughData)? {
        attr::connection::EXPECTED_PACKET_RATE => {
            let [lo, hi] = *request.data else {
                return Err(if request.data.len() < 2 {
                    CipError::NotEnoughData
                } else {
                    CipError::TooMuchData
                });
            };
            let length = write_value(output, request.data)?;
            Ok((
                length,
                ExplicitConnectionWrite::ExpectedPacketRate(u16::from_le_bytes([lo, hi])),
            ))
        }
        attr::connection::WATCHDOG_TIMEOUT_ACTION => {
            let [raw] = *request.data else {
                return Err(if request.data.is_empty() {
                    CipError::NotEnoughData
                } else {
                    CipError::TooMuchData
                });
            };
            let Some(
                action
                @ (WatchdogTimeoutAction::AutoDelete | WatchdogTimeoutAction::DeferredDelete),
            ) = WatchdogTimeoutAction::from_u8(raw)
            else {
                return Err(CipError::InvalidAttributeValue);
            };
            Ok((0, ExplicitConnectionWrite::WatchdogTimeoutAction(action)))
        }
        attr::connection::STATE..=attr::connection::CONSUMED_CONN_SIZE
        | attr::connection::PRODUCED_CONN_PATH_LEN..=attr::connection::PRODUCED_INHIBIT_TIME => {
            Err(CipError::AttributeNotSettable)
        }
        _ => Err(CipError::AttributeNotSupported),
    }
}

#[derive(Clone, Copy)]
enum IdentityField {
    VendorId,
    DeviceType,
    ProductCode,
    Revision,
    Status,
    SerialNumber,
    ProductName,
}

impl Identity {
    /// Checks the identification fields sent in a Duplicate MAC ID Check
    /// (CIP Vol. 1 Table 5A-2.4 and §5A-2.3.1.6).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] for reserved Vendor IDs or
    /// a zero serial number.
    pub const fn validate_network(vendor: u16, serial: u32) -> Result<(), CipError> {
        if Self::valid_vendor(vendor) && serial != 0 {
            Ok(())
        } else {
            Err(CipError::InvalidAttributeValue)
        }
    }

    const fn valid_vendor(vendor: u16) -> bool {
        !matches!(vendor, 0 | 0xff00..=0xfffa | 0xffff)
    }

    /// Validates the numeric attributes of Identity instance 1 (CIP Vol. 1
    /// Ed. 3.37 §§5A-2.3.1.1–4, 5A-2.3.1.6 and Table 5A-2.4).
    ///
    /// Assignment of Vendor IDs and uniqueness of serial numbers must be
    /// checked by the manufacturer. Device Type zero is deprecated. Special
    /// Vendor IDs `0xFFFB..=0xFFFE` depend on the applicable profile or link.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] for a reserved Vendor ID,
    /// Embedded Component type, zero product code or serial number, a major
    /// revision outside `1..=127` or a zero minor revision.
    pub const fn validate(&self) -> Result<(), CipError> {
        if self.valid_field(IdentityField::DeviceType)
            && self.valid_field(IdentityField::ProductCode)
            && self.valid_field(IdentityField::Revision)
        {
            Self::validate_network(self.vendor_id, self.serial_number)
        } else {
            Err(CipError::InvalidAttributeValue)
        }
    }

    const fn valid_field(&self, field: IdentityField) -> bool {
        match field {
            IdentityField::VendorId => Self::valid_vendor(self.vendor_id),
            IdentityField::DeviceType => self.device_type != 0xc8,
            IdentityField::ProductCode => self.product_code != 0,
            IdentityField::Revision => {
                matches!(self.major_revision, 1..=127) && self.minor_revision != 0
            }
            IdentityField::SerialNumber => self.serial_number != 0,
            IdentityField::Status | IdentityField::ProductName => true,
        }
    }

    /// Number of wire characters in the Product Name, excluding the length byte.
    ///
    /// Rust strings are UTF-8. Each character must fit in one ISO-8859-1
    /// octet on the wire (CIP Vol. 1 §§5A-2.3.1.7, C-2.1.2).
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidAttributeValue`] if the name exceeds 32
    /// characters or contains a character outside ISO-8859-1.
    pub fn product_name_len(name: &str) -> Result<u8, CipError> {
        if name.len() > 2 * MAX_PRODUCT_NAME_LEN {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut len = 0;
        for ch in name.chars() {
            if ch > '\u{ff}' || usize::from(len) == MAX_PRODUCT_NAME_LEN {
                return Err(CipError::InvalidAttributeValue);
            }
            len += 1;
        }
        Ok(len)
    }

    /// Parses a CIP Identity Reset (`0x05`) request payload (CIP Vol. 1 Ed. 3.37 §5A-2.4.1).
    ///
    /// An empty payload or `[0]` selects [`ResetKind::PowerCycle`]; `[1]` selects
    /// [`ResetKind::RestoreDefaults`].
    ///
    /// # Errors
    ///
    /// Returns [`CipError::InvalidParameter`] for unsupported 1-byte reset types
    /// or [`CipError::TooMuchData`] when more than one byte is supplied.
    pub const fn parse_reset(data: &[u8]) -> Result<ResetKind, CipError> {
        match data {
            [] | [0] => Ok(ResetKind::PowerCycle),
            [1] => Ok(ResetKind::RestoreDefaults),
            [_] => Err(CipError::InvalidParameter),
            _ => Err(CipError::TooMuchData),
        }
    }

    /// Routes a decoded Identity (`0x01`) read request, including `Get_Attributes_All`.
    ///
    /// The caller supplies the current `status` word and `name` (at most 32 Latin-1 characters).
    /// Rejects Reset (`0x05`) with [`CipError::ServiceNotSupported`] because this
    /// helper has no reset side-effect channel; use [`Identity::dispatch_with_reset`]
    /// when Reset is supported.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] for Reset (`0x05`) or unsupported
    /// services, or any [`CipError`] produced by [`Identity::dispatch_with_reset`].
    pub fn dispatch(
        &self,
        request: Request<'_>,
        output: &mut [u8],
        status: IdentityStatus,
        name: &str,
    ) -> Result<usize, CipError> {
        if request.path.class == class_id::IDENTITY
            && request.path.instance == 1
            && request.service == service::RESET
        {
            return Err(CipError::ServiceNotSupported);
        }
        let (len, reset) = self.dispatch_with_reset(request, output, status, name)?;
        if reset.is_some() {
            return Err(CipError::ServiceNotSupported);
        }
        Ok(len)
    }

    /// Dispatches an Identity (`0x01`) request including `Reset` (`0x05`).
    ///
    /// Supports Instance `0` class attributes `1..=3`, Instance `1`
    /// `Get_Attributes_All` (`0x01`), `Get_Attribute_Single` (`0x0E`, attributes
    /// `1..=7`), and `Reset` (`0x05`), returning `Some(ResetKind)` for the caller
    /// to execute after transmitting the reply.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] when the class, instance, service, attribute, payload,
    /// value, product name length, or output buffer capacity is invalid. In
    /// Major Unrecoverable Fault the object rejects Reset with
    /// [`CipError::DeviceStateConflict`] (Vol. 1 §5A-2.7).
    pub fn dispatch_with_reset(
        &self,
        request: Request<'_>,
        output: &mut [u8],
        status: IdentityStatus,
        name: &str,
    ) -> Result<(usize, Option<ResetKind>), CipError> {
        if request.path.class != class_id::IDENTITY {
            return Err(CipError::PathDestinationUnknown);
        }
        if request.path.instance == 0 {
            return Ok((
                dispatch_class_object(crate::classes::IDENTITY.revision, 1, 1, request, output)?,
                None,
            ));
        }
        if request.path.instance != 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        // Vol. 1 Table 5A-2.5. Clear reserved bits 1 and 3 even if a caller
        // supplied a raw status word. Preserve the vendor-defined nibbles.
        let status = status.difference(IdentityStatus::from_bits(0x000a));
        // Instance services cannot target a specific attribute. In particular,
        // an invalid embedded Reset path must never schedule a device restart.
        if matches!(
            request.service,
            service::GET_ATTRIBUTES_ALL | service::RESET
        ) && request.path.attribute.is_some()
        {
            return Err(CipError::PathSegmentError);
        }
        if request.service == service::GET_ATTRIBUTES_ALL {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            return self.write_all(output, status, name).map(|len| (len, None));
        }
        if request.service == service::RESET {
            if status.contains(IdentityStatus::MAJOR_UNRECOVERABLE_FAULT) {
                return Err(CipError::DeviceStateConflict);
            }
            return Ok((0, Some(Self::parse_reset(request.data)?)));
        }
        // CIP Vol. 1 Ed. 3.37 §5A-2.4 / CIP PCTS §4.0: Identity Instance 1 does not support SET (0x10).
        if request.service != service::GET_ATTRIBUTE_SINGLE {
            return Err(CipError::ServiceNotSupported);
        }
        let field = match request.path.attribute {
            Some(attr::identity::VENDOR_ID) => IdentityField::VendorId,
            Some(attr::identity::DEVICE_TYPE) => IdentityField::DeviceType,
            Some(attr::identity::PRODUCT_CODE) => IdentityField::ProductCode,
            Some(attr::identity::REVISION) => IdentityField::Revision,
            Some(attr::identity::STATUS) => IdentityField::Status,
            Some(attr::identity::SERIAL_NUMBER) => IdentityField::SerialNumber,
            Some(attr::identity::PRODUCT_NAME) => IdentityField::ProductName,
            _ => return Err(CipError::AttributeNotSupported),
        };
        read_only(request)?;
        if !self.valid_field(field) {
            return Err(CipError::InvalidAttributeValue);
        }
        let len = match field {
            IdentityField::VendorId => write_value(output, &self.vendor_id.to_le_bytes()),
            IdentityField::DeviceType => write_value(output, &self.device_type.to_le_bytes()),
            IdentityField::ProductCode => write_value(output, &self.product_code.to_le_bytes()),
            IdentityField::Revision => {
                write_value(output, &[self.major_revision, self.minor_revision])
            }
            IdentityField::Status => write_value(output, &status.bits().to_le_bytes()),
            IdentityField::SerialNumber => write_value(output, &self.serial_number.to_le_bytes()),
            IdentityField::ProductName => write_name(output, name),
        }?;
        Ok((len, None))
    }

    fn write_all(
        &self,
        output: &mut [u8],
        status: IdentityStatus,
        name: &str,
    ) -> Result<usize, CipError> {
        // Table 5A-2.17. Validate the variable-length suffix before committing
        // the fixed fields, so any error leaves the caller's buffer unchanged.
        let (head, tail) = output
            .split_first_chunk_mut::<IDENTITY_GAA_PREFIX_BYTES>()
            .ok_or(CipError::ReplyDataTooLarge)?;
        self.validate()?;
        let name_bytes = write_name(tail, name)?;
        let [v0, v1] = self.vendor_id.to_le_bytes();
        let [d0, d1] = self.device_type.to_le_bytes();
        let [p0, p1] = self.product_code.to_le_bytes();
        let [s0, s1] = status.bits().to_le_bytes();
        let [n0, n1, n2, n3] = self.serial_number.to_le_bytes();
        *head = [
            v0,
            v1,
            d0,
            d1,
            p0,
            p1,
            self.major_revision,
            self.minor_revision,
            s0,
            s1,
            n0,
            n1,
            n2,
            n3,
        ];
        Ok(head.len() + name_bytes)
    }
}

fn write_name(output: &mut [u8], name: &str) -> Result<usize, CipError> {
    let (first, tail) = output
        .split_first_mut()
        .ok_or(CipError::ReplyDataTooLarge)?;
    let n = Identity::product_name_len(name)?;
    let dest = tail
        .get_mut(..usize::from(n))
        .ok_or(CipError::ReplyDataTooLarge)?;
    *first = n;
    for (byte, ch) in dest.iter_mut().zip(name.chars()) {
        *byte = u8::try_from(ch).map_err(|_not_latin1| CipError::InvalidAttributeValue)?;
    }
    Ok(1 + dest.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectPath;

    const GET: u8 = service::GET_ATTRIBUTE_SINGLE;
    const SET: u8 = service::SET_ATTRIBUTE_SINGLE;
    const RESET: u8 = service::RESET;

    const VALID: Identity = Identity {
        vendor_id: 1,
        device_type: 0x1a,
        product_code: 1,
        major_revision: 1,
        minor_revision: 1,
        serial_number: 1,
    };
    const GET_ALL: Request<'static> = Request::service(service::GET_ATTRIBUTES_ALL, 1, 1, &[]);

    #[test]
    fn identity_numeric_limits_apply_to_single_and_all_reads() {
        // Vol. 1 §§5A-2.3.1.1–4 and 5A-2.3.1.6.
        let invalid = Err(CipError::InvalidAttributeValue);
        for vendor_id in 0..=u16::MAX {
            let expected = if matches!(vendor_id, 1..=0xfeff | 0xfffb..=0xfffe) {
                Ok(())
            } else {
                invalid
            };
            assert_eq!(Identity::validate_network(vendor_id, 1), expected);
            assert_eq!(Identity { vendor_id, ..VALID }.validate(), expected);
        }
        assert_eq!(Identity::validate_network(1, 0), invalid);
        for revision in 0..=u8::MAX {
            let major = Identity {
                major_revision: revision,
                ..VALID
            };
            let minor = Identity {
                minor_revision: revision,
                ..VALID
            };
            assert_eq!(major.validate().is_ok(), (1..=127).contains(&revision));
            assert_eq!(minor.validate().is_ok(), revision > 0);
        }
        for (attr, id) in [
            (
                1,
                Identity {
                    vendor_id: 0xff70,
                    ..VALID
                },
            ),
            (
                2,
                Identity {
                    device_type: 0xc8,
                    ..VALID
                },
            ),
            (
                3,
                Identity {
                    product_code: 0,
                    ..VALID
                },
            ),
            (
                4,
                Identity {
                    major_revision: 128,
                    ..VALID
                },
            ),
            (
                4,
                Identity {
                    minor_revision: 0,
                    ..VALID
                },
            ),
            (
                6,
                Identity {
                    serial_number: 0,
                    ..VALID
                },
            ),
        ] {
            let mut out = [0x55; 48];
            assert_eq!(id.validate(), invalid);
            for request in [Request::get_attribute(1, 1, attr), GET_ALL] {
                assert_eq!(
                    id.dispatch(request, &mut out, IdentityStatus::EMPTY, "DN"),
                    Err(CipError::InvalidAttributeValue)
                );
                assert_eq!(out, [0x55; 48]);
            }
            // An invalid product parameter must not block fault diagnosis.
            assert_eq!(
                id.dispatch(
                    Request::get_attribute(1, 1, 5),
                    &mut out,
                    IdentityStatus::EMPTY,
                    "DN"
                ),
                Ok(2)
            );
        }
    }

    #[test]
    fn identity_product_name_is_a_latin1_short_string() {
        // Vol. 1 §§5A-2.3.1.7, C-2.1.2. One Latin-1 octet per character.
        let get = Request::get_attribute(1, 1, 7);
        let mut out = [0x55; 48];
        let name = "Åµÿ";
        for (request, offset) in [(get, 0), (GET_ALL, 14)] {
            out.fill(0x55);
            let len = VALID
                .dispatch(request, &mut out, IdentityStatus::EMPTY, name)
                .unwrap();
            assert_eq!(&out[offset..len], &[3, 0xc5, 0xb5, 0xff]);
            assert_eq!(out[len], 0x55);
            let full = "éééééééééééééééééééééééééééééééé";
            assert_eq!(Identity::product_name_len(full), Ok(32));
            let len = VALID
                .dispatch(request, &mut out, IdentityStatus::EMPTY, full)
                .unwrap();
            assert_eq!(out[offset], 32);
            assert_eq!(&out[offset + 1..len], &[0xe9; 32]);
            out.fill(0x55);
            assert_eq!(
                VALID.dispatch(request, &mut out[..len - 1], IdentityStatus::EMPTY, full),
                Err(CipError::ReplyDataTooLarge)
            );
            assert_eq!(out, [0x55; 48]);
            for bad in ["12345678901234567890123456789012é", "A€", "😀"] {
                assert_eq!(
                    VALID.dispatch(request, &mut out, IdentityStatus::EMPTY, bad),
                    Err(CipError::InvalidAttributeValue)
                );
                assert_eq!(out, [0x55; 48]);
            }
        }
    }

    #[test]
    fn identity_reserved_bits_and_major_fault_reset_are_checked() {
        let mut out = [0; 32];
        let status = IdentityStatus::from_bits(0x085f);
        for (request, offset) in [(Request::get_attribute(1, 1, 5), 0), (GET_ALL, 8)] {
            VALID.dispatch(request, &mut out, status, "DN").unwrap();
            assert_eq!(&out[offset..offset + 2], &[0x55, 0x08]);
        }
        for data in [&[][..], &[0], &[1]] {
            let req = Request::service(RESET, 1, 1, data);
            assert_eq!(
                VALID.dispatch_with_reset(req, &mut out, status, "DN"),
                Err(CipError::DeviceStateConflict)
            );
            assert!(
                VALID
                    .dispatch_with_reset(
                        req,
                        &mut out,
                        IdentityStatus::MAJOR_RECOVERABLE_FAULT,
                        "DN"
                    )
                    .is_ok()
            );
        }
        let wrong_class = Request::service(RESET, 3, 1, &[]);
        assert_eq!(
            VALID.dispatch_with_reset(wrong_class, &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::PathDestinationUnknown)
        );
    }

    #[test]
    fn identity_get_all_uses_the_role_supplied_status_and_product_name() {
        // CIP Vol. 1 Ed. 3.37 §5A-2.4.2, table 5A-2.17.
        let identity = Identity {
            vendor_id: 0x1234,
            device_type: 3,
            product_code: 0x42,
            major_revision: 2,
            minor_revision: 4,
            serial_number: 0x1234_5678,
        };
        let req = Request::service(service::GET_ATTRIBUTES_ALL, 1, 1, &[]);
        let status = IdentityStatus::from_bits(0x0201);
        let mut bytes = [0; 17];
        assert_eq!(identity.dispatch(req, &mut bytes, status, "DN"), Ok(17));
        assert_eq!(
            bytes,
            [
                0x34, 0x12, 3, 0, 0x42, 0, 2, 4, 1, 2, 0x78, 0x56, 0x34, 0x12, 2, b'D', b'N'
            ]
        );
        let mut short = [0xa5; 16];
        assert_eq!(
            identity.dispatch(req, &mut short, status, "DN"),
            Err(CipError::ReplyDataTooLarge)
        );
        assert_eq!(short, [0xa5; 16]);
    }

    #[test]
    fn identity_instance_zero_single_attributes_and_reset_types() {
        // CIP Vol. 1 Ed. 3.37 §§5A-2.2, 5A-2.3, 5A-2.4.1.
        let identity = Identity {
            vendor_id: 0x1234,
            device_type: 0x1a,
            product_code: 0x42,
            major_revision: 2,
            minor_revision: 4,
            serial_number: 0x1234_5678,
        };
        let mut out = [0u8; 32];

        for attr in 1..=3 {
            let req = Request::get_attribute(1, 0, attr);
            assert_eq!(
                identity.dispatch_with_reset(req, &mut out, IdentityStatus::EMPTY, "DN"),
                Ok((2, None))
            );
            assert_eq!(&out[..2], &1u16.to_le_bytes());
        }

        let status = IdentityStatus::from_bits(0x0201);
        for (attr, expected) in [
            (1, &[0x34, 0x12][..]),
            (2, &[0x1a, 0x00]),
            (3, &[0x42, 0x00]),
            (4, &[2, 4]),
            (5, &[0x01, 0x02]),
            (6, &[0x78, 0x56, 0x34, 0x12]),
            (7, &[2, b'D', b'N']),
        ] {
            let req = Request::get_attribute(1, 1, attr);
            assert_eq!(
                identity.dispatch_with_reset(req, &mut out, status, "DN"),
                Ok((expected.len(), None))
            );
            assert_eq!(&out[..expected.len()], expected);
        }

        let reset_req = |data: &'static [u8]| Request::service(RESET, 1, 1, data);
        assert_eq!(
            identity.dispatch_with_reset(reset_req(&[]), &mut out, IdentityStatus::EMPTY, "DN"),
            Ok((0, Some(ResetKind::PowerCycle)))
        );
        assert_eq!(
            identity.dispatch_with_reset(reset_req(&[0]), &mut out, IdentityStatus::EMPTY, "DN"),
            Ok((0, Some(ResetKind::PowerCycle)))
        );
        assert_eq!(
            identity.dispatch_with_reset(reset_req(&[1]), &mut out, IdentityStatus::EMPTY, "DN"),
            Ok((0, Some(ResetKind::RestoreDefaults)))
        );
        assert_eq!(
            identity.dispatch_with_reset(reset_req(&[2]), &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            identity.dispatch_with_reset(reset_req(&[0, 0]), &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            identity.dispatch(reset_req(&[0]), &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::ServiceNotSupported)
        );
        // Identity::dispatch must reject Reset with ServiceNotSupported even for invalid payloads.
        assert_eq!(
            identity.dispatch(reset_req(&[2]), &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::ServiceNotSupported)
        );
        assert_eq!(
            identity.dispatch(reset_req(&[0, 0]), &mut out, IdentityStatus::EMPTY, "DN"),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn identity_set_is_unsupported_at_both_levels_without_settable_attributes() {
        let identity = Identity {
            vendor_id: 0x1234,
            device_type: 0x27,
            product_code: 0x42,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0x5566_7788,
        };
        let mut out = [0u8; 8];
        let class_unsupported_set = Request::set_attribute(1, 0, 99, &[0]);
        assert_eq!(
            identity.dispatch_with_reset(
                class_unsupported_set,
                &mut out,
                IdentityStatus::EMPTY,
                "DN"
            ),
            Err(CipError::ServiceNotSupported)
        );
        for instance in [0u16, 1] {
            let unsupported_svc = Request::new(0x35, ObjectPath::attribute(1, instance, 99), &[]);
            assert_eq!(
                identity.dispatch_with_reset(
                    unsupported_svc,
                    &mut out,
                    IdentityStatus::EMPTY,
                    "DN"
                ),
                Err(CipError::ServiceNotSupported)
            );
        }
        for attr in [1u16, 99u16] {
            let inst_set = Request::set_attribute(1, 1, attr, &[0, 0]);
            assert_eq!(
                identity.dispatch_with_reset(inst_set, &mut out, IdentityStatus::EMPTY, "DN"),
                Err(CipError::ServiceNotSupported)
            );
        }
    }

    #[test]
    fn explicit_connection_codec_handles_get_and_set_attributes() {
        let view = ExplicitConnectionView {
            state: ConnectionState::Established,
            produced_id: CanId::new(0x413).unwrap(),
            consumed_id: CanId::new(0x414).unwrap(),
            initial_comm_char: connection::INIT_COMM_GROUP2,
            produced_size: 128,
            consumed_size: 128,
            expected_packet_rate: 2_500,
            timeout_action: WatchdogTimeoutAction::AutoDelete,
        };
        let mut out = [0u8; 8];
        let get_attr = |a| Request::get_attribute(5, 1, a);
        assert_eq!(
            read_explicit_connection_attr(&view, get_attr(1), &mut out),
            Ok(1)
        );
        assert_eq!(out[0], ConnectionState::Established.as_u8());
        assert_eq!(
            read_explicit_connection_attr(&view, get_attr(7), &mut out),
            Ok(2)
        );
        assert_eq!(&out[..2], &128u16.to_le_bytes());
        assert_eq!(
            read_explicit_connection_attr(&view, get_attr(14), &mut out),
            Ok(0)
        );
        assert_eq!(
            read_explicit_connection_attr(&view, get_attr(99), &mut out),
            Err(CipError::AttributeNotSupported)
        );

        let set_epr = Request::set_attribute(5, 1, 9, &[50, 0]);
        assert_eq!(
            parse_explicit_connection_set(set_epr, &mut out),
            Ok((2, ExplicitConnectionWrite::ExpectedPacketRate(50)))
        );
        assert_eq!(&out[..2], &[50, 0]);

        let set_wta_deferred = Request::set_attribute(5, 1, 12, &[3]);
        assert_eq!(
            parse_explicit_connection_set(set_wta_deferred, &mut out),
            Ok((
                0,
                ExplicitConnectionWrite::WatchdogTimeoutAction(
                    WatchdogTimeoutAction::DeferredDelete
                )
            ))
        );
        let set_wta_timed_out = Request::set_attribute(5, 1, 12, &[0]);
        assert_eq!(
            parse_explicit_connection_set(set_wta_timed_out, &mut out),
            Err(CipError::InvalidAttributeValue)
        );
        let set_ro = Request::set_attribute(5, 1, 1, &[0]);
        assert_eq!(
            parse_explicit_connection_set(set_ro, &mut out),
            Err(CipError::AttributeNotSettable)
        );
        let _ = (GET, SET);
    }
}
