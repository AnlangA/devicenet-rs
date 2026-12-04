//! CIP object access helpers and the Identity class (`0x01`, CIP Vol. 1 Ed. 3.37 §5A-2).

use crate::protocol::{attr, identity_status, service};
use crate::{CipError, Request, ResetKind};

/// CIP Reset service code.
pub const RESET: u8 = service::RESET;
/// CIP Get_Attribute_Single service code.
pub const GET: u8 = service::GET_ATTRIBUTE_SINGLE;
/// CIP Set_Attribute_Single service code.
pub const SET: u8 = service::SET_ATTRIBUTE_SINGLE;

const IDENTITY_GAA_FIXED_BYTES: usize = 15;
const MAX_PRODUCT_NAME_LEN: usize = identity_status::MAX_PRODUCT_NAME_LEN;

/// Manufacturing identity, shared by the Identity object and Duplicate MAC ID checks.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Identity {
    /// ODVA-assigned Vendor ID.
    pub vendor_id: u16,
    /// CIP Device Type code.
    pub device_type: u16,
    /// Vendor-assigned Product Code.
    pub product_code: u16,
    /// Major revision byte.
    pub major_revision: u8,
    /// Minor revision byte.
    pub minor_revision: u8,
    /// Device serial number.
    pub serial_number: u32,
}

/// Copies service data into a bounded reply and returns the number of bytes written.
///
/// # Errors
///
/// Returns [`CipError::ReplyDataTooLarge`] if `output` is shorter than `value`.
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
pub fn read_only(request: Request<'_>) -> Result<(), CipError> {
    match request.service {
        GET if request.data.is_empty() => Ok(()),
        GET => Err(CipError::TooMuchData),
        SET => Err(CipError::AttributeNotSettable),
        _ => Err(CipError::ServiceNotSupported),
    }
}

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
    /// The caller supplies the current `status` word and `name` (at most 32 bytes).
    /// Rejects Reset (`0x05`) with [`CipError::ServiceNotSupported`] because this
    /// helper has no reset side-effect channel; use [`Identity::dispatch_product`]
    /// when Reset is supported.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::ServiceNotSupported`] for Reset (`0x05`) or unsupported
    /// services, or any [`CipError`] produced by [`Identity::dispatch_product`].
    pub fn dispatch(
        &self,
        request: Request<'_>,
        output: &mut [u8],
        status: u16,
        name: &str,
    ) -> Result<usize, CipError> {
        if request.path.instance == 1 && request.service == RESET {
            return Err(CipError::ServiceNotSupported);
        }
        let (len, reset) = self.dispatch_product(request, output, || status, || name)?;
        if reset.is_some() {
            return Err(CipError::ServiceNotSupported);
        }
        Ok(len)
    }

    /// Dispatches an Identity (`0x01`) request with lazy product status/name lookup and Reset handling.
    ///
    /// Validates the path and service before invoking `status` or `name`. Supports
    /// Instance `0` class attributes `1..=3`, Instance `1` `Get_Attributes_All`
    /// (`0x01`), `Get_Attribute_Single` (`0x0E`, attributes `1..=7`), and `Reset`
    /// (`0x05`), returning `Some(ResetKind)` for the caller to execute after replying.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] when the instance, service, attribute, payload,
    /// product name length, or output buffer capacity is invalid.
    pub fn dispatch_product<'a>(
        &self,
        request: Request<'_>,
        output: &mut [u8],
        status: impl FnOnce() -> u16,
        name: impl FnOnce() -> &'a str,
    ) -> Result<(usize, Option<ResetKind>), CipError> {
        if request.path.instance == 0 {
            if !matches!(request.service, GET | SET) {
                return Err(CipError::ServiceNotSupported);
            }
            if !matches!(
                request.path.attribute,
                Some(attr::CLASS_REVISION..=attr::CLASS_NUM_INSTANCES)
            ) {
                return Err(CipError::AttributeNotSupported);
            }
            read_only(request)?;
            return Ok((write_value(output, &1u16.to_le_bytes())?, None));
        }
        if request.path.instance != 1 {
            return Err(CipError::ObjectDoesNotExist);
        }
        if request.service == service::GET_ATTRIBUTES_ALL {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            if output.len() < IDENTITY_GAA_FIXED_BYTES {
                return Err(CipError::ReplyDataTooLarge);
            }
            let name = name();
            let n = name_length(name)?;
            // Volume 1 §5A-2.4.2, table 5A-2.17. Validate the output before writing.
            let dest = output
                .get_mut(..IDENTITY_GAA_FIXED_BYTES + usize::from(n))
                .ok_or(CipError::ReplyDataTooLarge)?;
            dest[..2].copy_from_slice(&self.vendor_id.to_le_bytes());
            dest[2..4].copy_from_slice(&self.device_type.to_le_bytes());
            dest[4..6].copy_from_slice(&self.product_code.to_le_bytes());
            dest[6] = self.major_revision;
            dest[7] = self.minor_revision;
            dest[8..10].copy_from_slice(&status().to_le_bytes());
            dest[10..14].copy_from_slice(&self.serial_number.to_le_bytes());
            dest[14] = n;
            dest[IDENTITY_GAA_FIXED_BYTES..].copy_from_slice(name.as_bytes());
            return Ok((dest.len(), None));
        }
        if request.service == RESET {
            return Ok((0, Some(Self::parse_reset(request.data)?)));
        }
        // CIP Vol. 1 Ed. 3.37 §5A-2.4 / CIP PCTS §4.0: Identity Instance 1 does not support SET (0x10).
        if request.service != GET {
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
        let len = match field {
            IdentityField::VendorId => write_value(output, &self.vendor_id.to_le_bytes()),
            IdentityField::DeviceType => write_value(output, &self.device_type.to_le_bytes()),
            IdentityField::ProductCode => write_value(output, &self.product_code.to_le_bytes()),
            IdentityField::Revision => {
                write_value(output, &[self.major_revision, self.minor_revision])
            }
            IdentityField::Status => {
                let dest = output.get_mut(..2).ok_or(CipError::ReplyDataTooLarge)?;
                dest.copy_from_slice(&status().to_le_bytes());
                Ok(2)
            }
            IdentityField::SerialNumber => write_value(output, &self.serial_number.to_le_bytes()),
            IdentityField::ProductName => {
                if output.is_empty() {
                    return Err(CipError::ReplyDataTooLarge);
                }
                let name = name();
                let n = name_length(name)?;
                let dest = output
                    .get_mut(..1 + usize::from(n))
                    .ok_or(CipError::ReplyDataTooLarge)?;
                dest[0] = n;
                dest[1..].copy_from_slice(name.as_bytes());
                Ok(dest.len())
            }
        }?;
        Ok((len, None))
    }
}

fn name_length(name: &str) -> Result<u8, CipError> {
    if name.len() > MAX_PRODUCT_NAME_LEN {
        Err(CipError::InvalidAttributeValue)
    } else {
        u8::try_from(name.len()).map_err(|_| CipError::InvalidAttributeValue)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ObjectPath;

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
        let req = Request {
            service: 1,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: None,
            },
            data: &[],
        };
        let mut bytes = [0; 17];
        assert_eq!(identity.dispatch(req, &mut bytes, 0x201, "DN"), Ok(17));
        assert_eq!(
            bytes,
            [
                0x34, 0x12, 3, 0, 0x42, 0, 2, 4, 1, 2, 0x78, 0x56, 0x34, 0x12, 2, b'D', b'N'
            ]
        );
        let mut short = [0xa5; 16];
        assert_eq!(
            identity.dispatch(req, &mut short, 0x201, "DN"),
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
            let req = Request {
                service: GET,
                path: ObjectPath {
                    class: 1,
                    instance: 0,
                    attribute: Some(attr),
                },
                data: &[],
            };
            assert_eq!(
                identity.dispatch_product(req, &mut out, || 0, || "DN"),
                Ok((2, None))
            );
            assert_eq!(&out[..2], &1u16.to_le_bytes());
        }

        for (attr, expected) in [
            (1, &[0x34, 0x12][..]),
            (2, &[0x1a, 0x00]),
            (3, &[0x42, 0x00]),
            (4, &[2, 4]),
            (5, &[0x01, 0x02]),
            (6, &[0x78, 0x56, 0x34, 0x12]),
            (7, &[2, b'D', b'N']),
        ] {
            let req = Request {
                service: GET,
                path: ObjectPath {
                    class: 1,
                    instance: 1,
                    attribute: Some(attr),
                },
                data: &[],
            };
            assert_eq!(
                identity.dispatch_product(req, &mut out, || 0x0201, || "DN"),
                Ok((expected.len(), None))
            );
            assert_eq!(&out[..expected.len()], expected);
        }

        let reset_req = |data: &'static [u8]| Request {
            service: RESET,
            path: ObjectPath {
                class: 1,
                instance: 1,
                attribute: None,
            },
            data,
        };
        assert_eq!(
            identity.dispatch_product(reset_req(&[]), &mut out, || 0, || "DN"),
            Ok((0, Some(ResetKind::PowerCycle)))
        );
        assert_eq!(
            identity.dispatch_product(reset_req(&[0]), &mut out, || 0, || "DN"),
            Ok((0, Some(ResetKind::PowerCycle)))
        );
        assert_eq!(
            identity.dispatch_product(reset_req(&[1]), &mut out, || 0, || "DN"),
            Ok((0, Some(ResetKind::RestoreDefaults)))
        );
        assert_eq!(
            identity.dispatch_product(reset_req(&[2]), &mut out, || 0, || "DN"),
            Err(CipError::InvalidParameter)
        );
        assert_eq!(
            identity.dispatch_product(reset_req(&[0, 0]), &mut out, || 0, || "DN"),
            Err(CipError::TooMuchData)
        );
        assert_eq!(
            identity.dispatch(reset_req(&[0]), &mut out, 0, "DN"),
            Err(CipError::ServiceNotSupported)
        );
        // Identity::dispatch must reject Reset with ServiceNotSupported even for invalid payloads.
        assert_eq!(
            identity.dispatch(reset_req(&[2]), &mut out, 0, "DN"),
            Err(CipError::ServiceNotSupported)
        );
        assert_eq!(
            identity.dispatch(reset_req(&[0, 0]), &mut out, 0, "DN"),
            Err(CipError::ServiceNotSupported)
        );
    }

    #[test]
    fn identity_set_checks_class_attribute_precedence_and_rejects_instance_set() {
        let identity = Identity {
            vendor_id: 0x1234,
            device_type: 0x27,
            product_code: 0x42,
            major_revision: 1,
            minor_revision: 2,
            serial_number: 0x5566_7788,
        };
        let mut out = [0u8; 8];
        let class_unsupported_set = Request {
            service: SET,
            path: ObjectPath {
                class: 1,
                instance: 0,
                attribute: Some(99),
            },
            data: &[0],
        };
        assert_eq!(
            identity.dispatch_product(class_unsupported_set, &mut out, || 0, || "DN"),
            Err(CipError::AttributeNotSupported)
        );
        for instance in [0u16, 1] {
            let unsupported_svc = Request {
                service: 0x35,
                path: ObjectPath {
                    class: 1,
                    instance,
                    attribute: Some(99),
                },
                data: &[],
            };
            assert_eq!(
                identity.dispatch_product(unsupported_svc, &mut out, || 0, || "DN"),
                Err(CipError::ServiceNotSupported)
            );
        }
        for attr in [1u16, 99u16] {
            let inst_set = Request {
                service: SET,
                path: ObjectPath {
                    class: 1,
                    instance: 1,
                    attribute: Some(attr),
                },
                data: &[0, 0],
            };
            assert_eq!(
                identity.dispatch_product(inst_set, &mut out, || 0, || "DN"),
                Err(CipError::ServiceNotSupported)
            );
        }
    }
}
