use crate::protocol::additional_status;
use core::error::Error;
use core::fmt;

/// Direction of a CIP I/O assembly endpoint relative to this device.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum IoDirection {
    /// Device-produced input assembly (sent to the scanner).
    Produced,
    /// Device-consumed output assembly (received from the scanner).
    Consumed,
}

/// Error returned when converting an unrecognized byte into a [`ResetKind`].
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct InvalidResetKind(pub u8);

impl fmt::Display for InvalidResetKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid reset kind {}", self.0)
    }
}

impl Error for InvalidResetKind {}

/// Class, instance and optional attribute after transport-specific decoding.
/// Instance zero addresses the CIP class object.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ObjectPath {
    /// CIP class identifier.
    pub class: u16,
    /// CIP instance identifier (`0` addresses the class object).
    pub instance: u16,
    /// Optional CIP attribute identifier.
    pub attribute: Option<u16>,
}

/// Decoded CIP explicit service request passed to an object dictionary or class.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Request<'a> {
    /// CIP service code (`0x00..=0x7F`).
    pub service: u8,
    /// Decoded target object path.
    pub path: ObjectPath,
    /// Service request payload bytes.
    pub data: &'a [u8],
}

/// Identity Reset service type (CIP Vol. 1 Ed. 3.37 §5A-2.4.1).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum ResetKind {
    /// Emulate cycling power as closely as possible while retaining NV attributes.
    PowerCycle = 0,
    /// Restore out-of-box defaults and then emulate cycling power.
    RestoreDefaults = 1,
}

impl ResetKind {
    /// Returns the wire reset type byte (`0` or `1`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a wire reset type byte into a [`ResetKind`], or `None` if unsupported.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::PowerCycle),
            1 => Some(Self::RestoreDefaults),
            _ => None,
        }
    }
}

impl TryFrom<u8> for ResetKind {
    type Error = InvalidResetKind;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(InvalidResetKind(value))
    }
}

impl From<ResetKind> for u8 {
    fn from(value: ResetKind) -> Self {
        value.as_u8()
    }
}

/// General status values emitted by the stack (CIP Vol. 1 Ed. 3.37, Table B-1.1).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum CipError {
    ConnectionFailure = 0x01,
    ResourceUnavailable = 0x02,
    PathSegmentError = 0x04,
    PathDestinationUnknown = 0x05,
    ServiceNotSupported = 0x08,
    InvalidAttributeValue = 0x09,
    AlreadyInRequestedMode = 0x0b,
    ObjectStateConflict = 0x0c,
    AttributeNotSettable = 0x0e,
    DeviceStateConflict = 0x10,
    ReplyDataTooLarge = 0x11,
    NotEnoughData = 0x13,
    AttributeNotSupported = 0x14,
    TooMuchData = 0x15,
    ObjectDoesNotExist = 0x16,
    StoreOperationFailure = 0x19,
    VendorSpecificError = 0x1f,
    InvalidParameter = 0x20,
    AttributeNotGettable = 0x2c,
}

impl CipError {
    /// Returns the CIP general status byte.
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Decodes a CIP general status byte emitted by the stack, or `None` if unmapped.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0x01 => Some(Self::ConnectionFailure),
            0x02 => Some(Self::ResourceUnavailable),
            0x04 => Some(Self::PathSegmentError),
            0x05 => Some(Self::PathDestinationUnknown),
            0x08 => Some(Self::ServiceNotSupported),
            0x09 => Some(Self::InvalidAttributeValue),
            0x0b => Some(Self::AlreadyInRequestedMode),
            0x0c => Some(Self::ObjectStateConflict),
            0x0e => Some(Self::AttributeNotSettable),
            0x10 => Some(Self::DeviceStateConflict),
            0x11 => Some(Self::ReplyDataTooLarge),
            0x13 => Some(Self::NotEnoughData),
            0x14 => Some(Self::AttributeNotSupported),
            0x15 => Some(Self::TooMuchData),
            0x16 => Some(Self::ObjectDoesNotExist),
            0x19 => Some(Self::StoreOperationFailure),
            0x1f => Some(Self::VendorSpecificError),
            0x20 => Some(Self::InvalidParameter),
            0x2c => Some(Self::AttributeNotGettable),
            _ => None,
        }
    }
}

impl fmt::Display for CipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::ConnectionFailure => "connection failure",
            Self::ResourceUnavailable => "resource unavailable",
            Self::PathSegmentError => "path segment error",
            Self::PathDestinationUnknown => "path destination unknown",
            Self::ServiceNotSupported => "service not supported",
            Self::InvalidAttributeValue => "invalid attribute value",
            Self::AlreadyInRequestedMode => "already in requested mode",
            Self::ObjectStateConflict => "object state conflict",
            Self::AttributeNotSettable => "attribute not settable",
            Self::DeviceStateConflict => "device state conflict",
            Self::ReplyDataTooLarge => "reply data too large",
            Self::NotEnoughData => "not enough data",
            Self::AttributeNotSupported => "attribute not supported",
            Self::TooMuchData => "too much data",
            Self::ObjectDoesNotExist => "object does not exist",
            Self::StoreOperationFailure => "store operation failure",
            Self::VendorSpecificError => "vendor specific error",
            Self::InvalidParameter => "invalid parameter",
            Self::AttributeNotGettable => "attribute not gettable",
        };
        f.write_str(text)
    }
}

impl Error for CipError {}

/// Failure of an explicit service. A standard error retains the stack's
/// object-specific mapping. A detailed error supplies both bytes of the
/// DeviceNet response (Vol. 3 Ed. 1.16 §2-7.3.4).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ExplicitError {
    /// Standard CIP general status mapped by the stack.
    Standard(CipError),
    /// Explicit DeviceNet general and additional status wire bytes.
    Detailed {
        /// Non-zero CIP general status byte.
        general: core::num::NonZeroU8,
        /// Additional status byte (`0xFF` when none).
        additional: u8,
    },
}

impl ExplicitError {
    /// Construct a wire status, including a vendor or object-class-specific
    /// general status (CIP Vol. 1 Ed. 3.37, Appendix B). Zero denotes success.
    #[must_use]
    pub const fn from_codes(general: u8, additional: u8) -> Option<Self> {
        match core::num::NonZeroU8::new(general) {
            Some(general) => Some(Self::Detailed {
                general,
                additional,
            }),
            None => None,
        }
    }

    /// Pairs a standard [`CipError`] with a DeviceNet additional status byte.
    #[must_use]
    pub const fn with_additional(error: CipError, additional: u8) -> Self {
        match core::num::NonZeroU8::new(error.code()) {
            Some(general) => Self::Detailed {
                general,
                additional,
            },
            None => Self::Standard(error),
        }
    }

    /// Returns the CIP general status byte.
    #[must_use]
    pub const fn general(self) -> u8 {
        match self {
            Self::Standard(err) => err.code(),
            Self::Detailed { general, .. } => general.get(),
        }
    }

    /// Returns the DeviceNet additional status byte (`0xFF` for standard errors).
    #[must_use]
    pub const fn additional(self) -> u8 {
        match self {
            Self::Standard(_) => additional_status::NONE,
            Self::Detailed { additional, .. } => additional,
        }
    }

    /// Returns `(general, additional)` DeviceNet wire status bytes.
    #[must_use]
    pub const fn codes(self) -> (u8, u8) {
        (self.general(), self.additional())
    }
}

impl fmt::Display for ExplicitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Standard(err) => err.fmt(f),
            Self::Detailed {
                general,
                additional,
            } => write!(
                f,
                "explicit CIP status 0x{:02x}/0x{:02x}",
                general.get(),
                additional
            ),
        }
    }
}

impl Error for ExplicitError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Standard(err) => Some(err),
            Self::Detailed { .. } => None,
        }
    }
}

impl From<CipError> for ExplicitError {
    fn from(error: CipError) -> Self {
        Self::Standard(error)
    }
}

/// Accepts decoded requests and writes response service data into the caller's
/// buffer. Success returns the number of bytes written, including zero for an
/// empty response. The caller discards the buffer on error.
pub trait ObjectDictionary {
    /// Returns `true` if `Connection` (`0x05/2`) path attributes (`14`/`16`) may select assemblies.
    fn supports_io_path_config(&self) -> bool {
        false
    }
    /// Resolves the byte length of an I/O assembly endpoint for the given [`IoDirection`]
    /// when configuring `0x05/2/14..=16`.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if dynamic I/O path configuration is unsupported
    /// or the target assembly instance is invalid for the requested direction.
    fn resolve_io_assembly_size(
        &self,
        _instance: u16,
        _direction: IoDirection,
    ) -> Result<usize, CipError> {
        Err(CipError::AttributeNotSettable)
    }
    /// Validate both I/O endpoint IDs before committing the connection.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the selected input/output assembly pair is
    /// invalid or incompatible in the current device state.
    fn validate_io_assemblies(
        &self,
        _input: Option<u16>,
        _output: Option<u16>,
    ) -> Result<(), CipError> {
        Ok(())
    }
    /// A valid I/O image has been delivered to the application.
    fn io_data_received(&mut self) {}
    /// Sent once after the connection becomes established.
    fn io_connection_opened(&mut self, _input: Option<u16>, _output: Option<u16>) {}
    /// Sent once when the established connection is released or times out.
    fn io_connection_closed(&mut self, _input: Option<u16>, _output: Option<u16>) {}

    /// Short product description for the Identity object, at most 32 encoded bytes.
    fn product_name(&self) -> &str {
        "DeviceNet Device"
    }

    /// Application-configured bit (2) and fault bits (8..11) for Identity.Status.
    fn identity_status(&self) -> u16 {
        0
    }

    /// Reset the application according to `kind` (`PowerCycle` retains NV parameters;
    /// `RestoreDefaults` restores factory defaults).
    fn reset_application(&mut self, _kind: ResetKind) {}

    /// Write the unique CIP class IDs implemented by this dictionary into `out`
    /// (up to `out.len()`), returning the number of IDs written (`<= out.len()`).
    fn class_ids(&self, _out: &mut [u16]) -> usize {
        0
    }

    /// Claims an operation when adding to a generic device's built-in classes.
    /// Opaque dictionaries continue to receive requests for application classes.
    /// Use `DeclaredDictionary` to attach a matcher to an existing dictionary.
    fn claims_extension(&self, _path: ObjectPath, _service: u8) -> bool {
        false
    }

    /// Handles a decoded CIP request and writes response data into `output`.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] when the target object, service, attribute,
    /// payload, state, or output buffer capacity rejects the request.
    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError>;

    /// Explicit-message entry point. Override this to supply a detailed error
    /// for an application service. Each request invokes one dispatch path.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] describing the CIP general and optional
    /// additional status codes to emit on the wire.
    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.dispatch(request, output).map_err(ExplicitError::from)
    }
}

/// A statically identifiable object class. The class handles its own class
/// object, instances, services and attributes (CIP Vol. 1 Ed. 3.37, Ch. 4).
pub trait CipClass {
    /// CIP class identifier handled by this implementation.
    const CLASS_ID: u16;

    /// Validate both I/O endpoint IDs before committing the connection.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] if the proposed I/O assembly pairing is rejected.
    fn validate_io_assemblies(
        &self,
        _input: Option<u16>,
        _output: Option<u16>,
    ) -> Result<(), CipError> {
        Ok(())
    }
    /// A valid I/O image has been delivered to the application.
    fn io_data_received(&mut self) {}
    /// Sent once after the connection becomes established.
    fn io_connection_opened(&mut self, _input: Option<u16>, _output: Option<u16>) {}
    /// Sent once when the established connection is released or times out.
    fn io_connection_closed(&mut self, _input: Option<u16>, _output: Option<u16>) {}

    /// A registered class owns the entire class by default. Narrow this to
    /// individual operations when composing implementations of the same class.
    fn declares(&self, path: ObjectPath, _service: u8) -> bool {
        path.class == Self::CLASS_ID
    }

    /// Handles a decoded CIP request targeting this class.
    ///
    /// # Errors
    ///
    /// Returns a [`CipError`] when the request cannot be satisfied.
    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError>;

    /// The class may return its own general and additional status on the wire.
    ///
    /// # Errors
    ///
    /// Returns an [`ExplicitError`] describing the wire error response.
    fn dispatch_explicit(
        &mut self,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        self.dispatch(request, output).map_err(ExplicitError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const _: () = {
        const fn assert_error_bounds<T: Error + Send + Sync + 'static>() {}
        assert_error_bounds::<InvalidResetKind>();
        assert_error_bounds::<CipError>();
        assert_error_bounds::<ExplicitError>();
    };

    #[test]
    fn cip_error_and_reset_kind_round_trip() {
        let codes = [
            (0x01, CipError::ConnectionFailure),
            (0x02, CipError::ResourceUnavailable),
            (0x04, CipError::PathSegmentError),
            (0x05, CipError::PathDestinationUnknown),
            (0x08, CipError::ServiceNotSupported),
            (0x09, CipError::InvalidAttributeValue),
            (0x0b, CipError::AlreadyInRequestedMode),
            (0x0c, CipError::ObjectStateConflict),
            (0x0e, CipError::AttributeNotSettable),
            (0x10, CipError::DeviceStateConflict),
            (0x11, CipError::ReplyDataTooLarge),
            (0x13, CipError::NotEnoughData),
            (0x14, CipError::AttributeNotSupported),
            (0x15, CipError::TooMuchData),
            (0x16, CipError::ObjectDoesNotExist),
            (0x19, CipError::StoreOperationFailure),
            (0x1f, CipError::VendorSpecificError),
            (0x20, CipError::InvalidParameter),
            (0x2c, CipError::AttributeNotGettable),
        ];
        for (code, variant) in codes {
            assert_eq!(variant.code(), code);
            assert_eq!(CipError::from_code(code), Some(variant));
            assert!(variant.source().is_none());
        }
        assert_eq!(CipError::from_code(0x00), None);
        assert_eq!(CipError::from_code(0xff), None);

        let std_err = ExplicitError::from(CipError::InvalidParameter);
        assert!(std_err.source().is_some());
        assert_eq!(std_err.codes(), (0x20, 0xff));
        let detailed = ExplicitError::from_codes(0x20, 0x02).unwrap();
        assert!(detailed.source().is_none());
        assert_eq!(detailed.codes(), (0x20, 0x02));
        assert_eq!(
            ExplicitError::with_additional(CipError::InvalidParameter, 0x02),
            detailed
        );
        let mut buf = [0u8; 64];
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{std_err}")),
            "invalid parameter"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{detailed}")),
            "explicit CIP status 0x20/0x02"
        );
        assert_eq!(
            fmt_to_buf(&mut buf, format_args!("{}", InvalidResetKind(7))),
            "invalid reset kind 7"
        );

        assert_eq!(ResetKind::try_from(0), Ok(ResetKind::PowerCycle));
        assert_eq!(ResetKind::try_from(1), Ok(ResetKind::RestoreDefaults));
        assert_eq!(ResetKind::try_from(2), Err(InvalidResetKind(2)));
        assert_eq!(u8::from(ResetKind::PowerCycle), 0);
        assert_eq!(u8::from(ResetKind::RestoreDefaults), 1);
    }

    fn fmt_to_buf<'a>(buf: &'a mut [u8], args: fmt::Arguments<'_>) -> &'a str {
        struct Writer<'a> {
            buf: &'a mut [u8],
            len: usize,
        }
        impl fmt::Write for Writer<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                let bytes = s.as_bytes();
                let end = self.len.checked_add(bytes.len()).ok_or(fmt::Error)?;
                let dst = self.buf.get_mut(self.len..end).ok_or(fmt::Error)?;
                dst.copy_from_slice(bytes);
                self.len = end;
                Ok(())
            }
        }
        let mut writer = Writer { buf, len: 0 };
        fmt::write(&mut writer, args).unwrap();
        let len = writer.len;
        core::str::from_utf8(&buf[..len]).unwrap()
    }
}
