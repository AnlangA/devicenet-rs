/// Class, instance and optional attribute after transport-specific decoding.
/// Instance zero addresses the CIP class object.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ObjectPath {
    pub class: u16,
    pub instance: u16,
    pub attribute: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request<'a> {
    pub service: u8,
    pub path: ObjectPath,
    pub data: &'a [u8],
}

/// Identity Reset service type (CIP Vol. 1 Ed. 3.37 §5A-2.4.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ResetKind {
    /// Emulate cycling power as closely as possible while retaining NV attributes.
    PowerCycle = 0,
    /// Restore out-of-box defaults and then emulate cycling power.
    RestoreDefaults = 1,
}

impl ResetKind {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::PowerCycle),
            1 => Some(Self::RestoreDefaults),
            _ => None,
        }
    }
}

impl TryFrom<u8> for ResetKind {
    type Error = ();

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(())
    }
}

impl From<ResetKind> for u8 {
    fn from(value: ResetKind) -> Self {
        value.as_u8()
    }
}

/// General status values emitted by the stack (CIP Vol. 1 Ed. 3.37, Table B-1.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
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
    pub const fn code(self) -> u8 {
        self as u8
    }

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

/// Failure of an explicit service. A standard error retains the stack's
/// object-specific mapping. A detailed error supplies both bytes of the
/// DeviceNet response (Vol. 3 Ed. 1.16 §2-7.3.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExplicitError {
    Standard(CipError),
    Detailed {
        general: core::num::NonZeroU8,
        additional: u8,
    },
}

impl ExplicitError {
    /// Construct a wire status, including a vendor or object-class-specific
    /// general status (CIP Vol. 1 Ed. 3.37, Appendix B). Zero denotes success.
    pub const fn from_codes(general: u8, additional: u8) -> Option<Self> {
        match core::num::NonZeroU8::new(general) {
            Some(general) => Some(Self::Detailed {
                general,
                additional,
            }),
            None => None,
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
    /// Resolves the byte length of an I/O assembly endpoint (`producing == true` for produced
    /// input assemblies, `false` for consumed output assemblies) when configuring `0x05/2/14..=16`.
    fn resolve_io_assembly_size(
        &self,
        _instance: u16,
        _producing: bool,
    ) -> Result<usize, CipError> {
        Err(CipError::AttributeNotSettable)
    }
    /// Validate both I/O endpoint IDs before committing the connection.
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

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError>;

    /// Explicit-message entry point. Override this to supply a detailed error
    /// for an application service. Each request invokes one dispatch path.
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
    const CLASS_ID: u16;

    /// Validate both I/O endpoint IDs before committing the connection.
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

    fn dispatch(&mut self, request: Request<'_>, output: &mut [u8]) -> Result<usize, CipError>;

    /// The class may return its own general and additional status on the wire.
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
        }
        assert_eq!(CipError::from_code(0x00), None);
        assert_eq!(CipError::from_code(0xff), None);

        assert_eq!(ResetKind::try_from(0), Ok(ResetKind::PowerCycle));
        assert_eq!(ResetKind::try_from(1), Ok(ResetKind::RestoreDefaults));
        assert_eq!(ResetKind::try_from(2), Err(()));
        assert_eq!(u8::from(ResetKind::PowerCycle), 0);
        assert_eq!(u8::from(ResetKind::RestoreDefaults), 1);
    }
}
