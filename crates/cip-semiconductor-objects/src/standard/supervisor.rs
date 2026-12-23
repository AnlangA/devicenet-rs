//! S-Device Supervisor (`0x30`, CIP Vol. 1 Ed. 3.37 §5A-35) state model and explicit dispatch.

use core::fmt;

use devicenet_core::objects::write_value;
use devicenet_core::{
    AttributeServer, CipError, ClassDescriptor, ClassServer, ExplicitError, ObjectPath, Request,
};

use crate::protocol::{attr, class_id, limits, s_service};
use crate::{
    DeviceCapabilities, EmfcDeviceException0, EmfcDeviceException1, ExceptionStatus,
    SemiconductorDevice,
};

use super::types::{ExceptionDetail, ProfileKind, StandardValue};
use super::{decode_bool, decode_usint, ensure_empty, write_standard_or_ro};

/// S-Device Supervisor (`0x30/1/11`) state machine states (CIP Vol. 1 §5A-35.3.6 Table 5A-35.3).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SupervisorState {
    /// Power-up or diagnostic self-test in progress (`1`).
    SelfTesting = 1,
    /// Ready and idle; accepts configuration, setpoint writes, and `Start` (`2`).
    #[default]
    Idle = 2,
    /// Recoverable self-test failure; outputs inhibited until `Recover` or `Reset` (`3`).
    SelfTestException = 3,
    /// Active closed-loop execution; accepts setpoint writes, `Stop`, and `Abort` (`4`).
    Executing = 4,
    /// Aborted state; outputs inhibited until `Recover` or `Reset` (`5`).
    Abort = 5,
    /// Unrecoverable critical fault; rejects operational services and output writes (`6`).
    CriticalFault = 6,
}

impl SupervisorState {
    /// Reads the state used by Device Status, output guards and command validation.
    ///
    /// Applications can implement the dedicated state hook or provide the
    /// `Device_Status` USINT through [`SemiconductorDevice::read_standard`].
    /// Returns `None` if neither source is implemented.
    ///
    /// # Errors
    ///
    /// Propagates backend failures and rejects a malformed fallback value.
    pub fn read<D: SemiconductorDevice + ?Sized>(device: &D) -> Result<Option<Self>, CipError> {
        match device.supervisor_state() {
            Ok(state) => return Ok(Some(state)),
            Err(CipError::AttributeNotSupported) => {}
            Err(err) => return Err(err),
        }
        let path = ObjectPath::attribute(class_id::SUPERVISOR, 1, attr::supervisor::DEVICE_STATUS);
        match device.read_standard(path) {
            Ok(StandardValue::Usint(raw)) => Self::try_from(raw).map(Some),
            Ok(_) => Err(CipError::InvalidAttributeValue),
            Err(CipError::AttributeNotSupported) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// Resolve one operation against an authoritative reader, or the last
    /// committed transition when the application supplies no state reader.
    pub(crate) fn resolve<D: SemiconductorDevice + ?Sized>(
        self,
        device: &D,
    ) -> Result<Self, CipError> {
        Ok(Self::read(device)?.unwrap_or(self))
    }

    /// Returns the raw `USINT` supervisor state code (`1..=6`).
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Decodes a raw `USINT` supervisor state (`1..=6`).
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::SelfTesting),
            2 => Some(Self::Idle),
            3 => Some(Self::SelfTestException),
            4 => Some(Self::Executing),
            5 => Some(Self::Abort),
            6 => Some(Self::CriticalFault),
            _ => None,
        }
    }

    /// Returns `true` if explicit output writes (setpoint / override / actuator) are allowed.
    #[must_use]
    pub const fn allows_output_write(self) -> bool {
        matches!(self, Self::Idle | Self::Executing)
    }
}

impl TryFrom<u8> for SupervisorState {
    type Error = CipError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        Self::from_u8(value).ok_or(CipError::InvalidAttributeValue)
    }
}

impl From<SupervisorState> for u8 {
    fn from(state: SupervisorState) -> Self {
        state.as_u8()
    }
}

impl fmt::Display for SupervisorState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SelfTesting => "self-testing",
            Self::Idle => "idle",
            Self::SelfTestException => "self-test-exception",
            Self::Executing => "executing",
            Self::Abort => "abort",
            Self::CriticalFault => "critical-fault",
        })
    }
}

/// Explicit service commands targeting S-Device Supervisor (`0x30/1`).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisorCommand {
    /// `Reset` (`0x05`) restarts the power-up self-test.
    Reset,
    /// `Start` (`0x06`): transition from [`SupervisorState::Idle`] to [`SupervisorState::Executing`].
    Start,
    /// `Stop` (`0x07`): transition from [`SupervisorState::Executing`] to [`SupervisorState::Idle`].
    Stop,
    /// `Abort` (`0x4B`): immediately abort execution and enter [`SupervisorState::Abort`].
    Abort,
    /// `Perform_Diagnostics` (`0x4E`): run standard (`0`) or vendor (`128..=255`) diagnostic test ID (`1..=63` reserved and `64..=127` undefined in device profile).
    PerformDiagnostics(u8),
    /// `Recover` (`0x4C`) exits `Abort` to `Idle` or restarts a self-test.
    Recover,
}

impl SupervisorCommand {
    /// Returns the state immediately after accepting this command
    /// (CIP Vol. 1 Ed. 3.37 Table 5A-35.12). Completing a self-test is a
    /// separate event. Diagnostics performed in `Abort` preserve that state.
    ///
    /// # Errors
    ///
    /// Returns [`CipError::AlreadyInRequestedMode`] for repeated Start,
    /// Stop or Abort and [`CipError::ObjectStateConflict`] if blocked.
    pub const fn target_state(self, current: SupervisorState) -> Result<SupervisorState, CipError> {
        use SupervisorState::{
            Abort, CriticalFault, Executing, Idle, SelfTestException, SelfTesting,
        };
        match (self, current) {
            (_, CriticalFault) => Err(CipError::ObjectStateConflict),
            (Self::Start, Executing) | (Self::Stop, Idle) | (Self::Abort, Abort) => {
                Err(CipError::AlreadyInRequestedMode)
            }
            (Self::Start, Idle) => Ok(Executing),
            (Self::Stop, Executing) | (Self::Recover, Abort) => Ok(Idle),
            (Self::Abort, Idle | Executing | SelfTesting)
            | (Self::PerformDiagnostics(_), Abort) => Ok(Abort),
            (Self::Reset | Self::PerformDiagnostics(_), _)
            | (Self::Recover, SelfTesting | SelfTestException) => Ok(SelfTesting),
            _ => Err(CipError::ObjectStateConflict),
        }
    }
}

/// I/O lifecycle notifications delivered to [`SemiconductorDevice::supervisor_event`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisorEvent {
    /// An I/O connection was opened. Execution begins with the first valid data.
    IoOpened,
    /// Fresh cyclic/poll I/O output data arrived from the scanner.
    IoDataReceived,
    /// An active I/O connection closed.
    IoClosed,
    /// An I/O watchdog expired without necessarily removing the binding.
    IoTimedOut,
}

impl SupervisorEvent {
    /// Returns the state transition caused by I/O, or `None` for an ignored
    /// event (CIP Vol. 1 Ed. 3.37 Table 5A-35.12).
    #[must_use]
    pub const fn target_state(self, current: SupervisorState) -> Option<SupervisorState> {
        match (self, current) {
            (Self::IoDataReceived, SupervisorState::Idle) => Some(SupervisorState::Executing),
            (Self::IoClosed | Self::IoTimedOut, SupervisorState::Executing) => {
                Some(SupervisorState::Idle)
            }
            _ => None,
        }
    }
}

fn check_supervisor_output_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    fallback: SupervisorState,
    conflict: CipError,
) -> Result<(), CipError> {
    if fallback.resolve(device)?.allows_output_write() {
        Ok(())
    } else {
        Err(conflict)
    }
}

/// Checks Supervisor state before permitting Controller setpoint (`0x33/1/6`) or
/// Output Assembly (`0x04`) writes.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::DeviceStateConflict`] (`0x10`). S-Analog Actuator (`0x32/1/5..=6`) writes use
/// [`ensure_actuator_writable`] (`CipError::ObjectStateConflict`, `0x0C`).
pub(crate) fn ensure_output_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    fallback: SupervisorState,
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, fallback, CipError::DeviceStateConflict)
}

/// Checks Supervisor state before permitting S-Analog Actuator (`0x32/1/5..=6`) writes.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::ObjectStateConflict`] (`0x0C`) per CIP Vol. 1 §5A-37 & CIP PCTS §4.35.
pub(crate) fn ensure_actuator_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    fallback: SupervisorState,
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, fallback, CipError::ObjectStateConflict)
}

// Tables 5A-35.2, 6-29.9 and 6-39.9. Product-specific text comes from
// the device. The controller type and SEMI revision have profile defaults.
fn read_text<D: SemiconductorDevice + ?Sized>(
    device: &D,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
    path: ObjectPath,
    output: &mut [u8],
) -> Result<usize, CipError> {
    const REVISION: &[u8] = b"\x08E54-0997";
    let value = match device.read_standard(path) {
        Ok(value) => value,
        Err(CipError::AttributeNotSupported) if path.attribute == Some(3) => {
            let text = match (profile, capabilities.supports_actuator()) {
                (ProfileKind::Mfc, true) => &b"\x03MFC"[..],
                (ProfileKind::Mfc, false) => &b"\x03MFM"[..],
                (ProfileKind::Emfc, true) => &b"\x04EMFC"[..],
                (ProfileKind::Emfc, false) => &b"\x04EMFM"[..],
            };
            return write_value(output, text);
        }
        Err(CipError::AttributeNotSupported) if path.attribute == Some(4) => {
            return write_value(output, REVISION);
        }
        Err(err) => return Err(err),
    };
    let text = match &value {
        StandardValue::ShortString(text) => text.as_bytes(),
        StandardValue::Bytes(raw) => match raw.as_slice() {
            [len, text @ ..] if usize::from(*len) == text.len() => text,
            _ => return Err(CipError::InvalidAttributeValue),
        },
        _ => return Err(CipError::InvalidAttributeValue),
    };
    let valid = match path.attribute {
        Some(3) => match profile {
            ProfileKind::Mfc => matches!(text, b"MFC" | b"MFM"),
            ProfileKind::Emfc => matches!(text, b"EMFC" | b"EMFM"),
        },
        Some(4) => text == b"E54-0997",
        Some(5 | 6) => text.len() <= 20,
        Some(7 | 8) => text.len() <= 6,
        Some(9) => text.len() <= 30,
        Some(10) => text.len() <= 50,
        _ => false,
    };
    if !valid || text.iter().any(|byte| !byte.is_ascii()) {
        return Err(CipError::InvalidAttributeValue);
    }
    value.encode(profile, output)
}

// Vol. 1 Tables 5A-35.5, 6-29.10 and 6-39.10. Both typed and already
// serialized application values must observe the same reserved bits.
fn normalize_detail(
    value: &StandardValue,
    profile: ProfileKind,
    attribute: u16,
) -> Result<ExceptionDetail, CipError> {
    let detail = match value {
        StandardValue::ExceptionDetail(detail) => *detail,
        StandardValue::Bytes(raw) => match (profile, raw.as_slice()) {
            (ProfileKind::Mfc, &[2, c0, c1, 1, d0, 1, manufacturer]) => {
                ExceptionDetail::mfc([c0, c1], d0, manufacturer)
            }
            (ProfileKind::Emfc, &[2, c0, c1, 2, d0, d1, 1, manufacturer]) => {
                ExceptionDetail::emfc([c0, c1], [d0, d1], manufacturer)
            }
            _ => return Err(CipError::InvalidAttributeValue),
        },
        _ => return Err(CipError::InvalidAttributeValue),
    };
    let mut masked =
        ExceptionDetail::emfc_masked(detail.common, detail.device, detail.manufacturer);
    if attribute == attr::supervisor::EXCEPTION_DETAIL_ALARM {
        // Invalid readings are warning-only. §6-39.9.1 applies the same
        // mapping to the pressure and temperature sensors as to flow.
        masked.device[0] &= !EmfcDeviceException0::FLOW_NOT_READING_VALID.bits();
        masked.device[1] &= !(EmfcDeviceException1::PRESSURE_NOT_READING_VALID
            | EmfcDeviceException1::TEMP_NOT_READING_VALID)
            .bits();
    }
    match profile {
        // Only one device byte in Table 6-29.10. Do not include a hidden
        // second byte in the summary of an MFC.
        ProfileKind::Mfc => masked.device[1] = 0,
        // Table 6-39.10 fixes all bits in the manufacturer's byte at zero.
        ProfileKind::Emfc => masked.manufacturer = 0,
    }
    Ok(masked)
}

fn read_detail<D: SemiconductorDevice + ?Sized>(
    device: &D,
    profile: ProfileKind,
    attribute: u16,
) -> Result<ExceptionDetail, CipError> {
    let path = ObjectPath::attribute(class_id::SUPERVISOR, 1, attribute);
    match device.read_standard(path) {
        Ok(value) => normalize_detail(&value, profile, attribute),
        Err(CipError::AttributeNotSupported) => Ok(ExceptionDetail::default()),
        Err(err) => Err(err),
    }
}

// Vol. 1 §5A-35.3.7, Table 5A-35.4. Only the expanded method derives
// its six flags from the detail fields. Explicit and I/O reads share this
// path, including all profile masks and application read errors.
pub(crate) fn exception_status<D: SemiconductorDevice + ?Sized>(
    device: &D,
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
    status: ExceptionStatus,
) -> Result<ExceptionStatus, CipError> {
    let status = status.for_profile(capabilities);
    if !status.contains(ExceptionStatus::EXPANDED) {
        return Ok(status);
    }
    let summarize = |attribute| {
        let detail = read_detail(device, profile, attribute)?;
        Ok::<u8, CipError>(
            u8::from(detail.common != [0; 2])
                | (u8::from(detail.device != [0; 2]) << 1)
                | (u8::from(detail.manufacturer != 0) << 2),
        )
    };
    let alarm = summarize(attr::supervisor::EXCEPTION_DETAIL_ALARM)?;
    let warning = summarize(attr::supervisor::EXCEPTION_DETAIL_WARNING)?;
    Ok(ExceptionStatus::EXPANDED | ExceptionStatus::from_bits(alarm | (warning << 4)))
}

pub(crate) struct Supervisor;

impl Supervisor {
    pub(super) const DESCRIPTOR: ClassDescriptor =
        ClassDescriptor::new(class_id::SUPERVISOR, attr::SUPERVISOR_CLASS_REVISION);
    pub(super) const fn supported(_: DeviceCapabilities) -> bool {
        true
    }
}

impl<C: super::Context> ClassServer<C> for Supervisor {
    const CLASS: ClassDescriptor = Self::DESCRIPTOR;

    fn enabled(ctx: &C) -> bool {
        Self::supported(ctx.capabilities())
    }

    fn class_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        super::read_class::<C, Self>(ctx, request, output)
    }

    fn instance_service(
        ctx: &mut C,
        request: Request<'_>,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        Self::check_instance(ctx, request.path.instance)?;
        if request.path.attribute.is_some()
            && matches!(
                request.service,
                s_service::SUPERVISOR_RESET
                    | s_service::SUPERVISOR_PERFORM_DIAGNOSTICS
                    | s_service::SUPERVISOR_START
                    | s_service::SUPERVISOR_STOP
                    | s_service::SUPERVISOR_ABORT
                    | s_service::SUPERVISOR_RECOVER
            )
        {
            return Err(CipError::PathSegmentError.into());
        }
        let command = match request.service {
            s_service::SUPERVISOR_RESET => {
                match request.data {
                    [] | [0] => {}
                    [_] => return Err(CipError::InvalidParameter.into()),
                    _ => return Err(CipError::TooMuchData.into()),
                }
                SupervisorCommand::Reset
            }
            s_service::SUPERVISOR_PERFORM_DIAGNOSTICS => {
                let id = decode_usint(request.data)?;
                // Vol. 1 Ed. 3.37 Table 5A-35.10 reserves 1..=63. Neither
                // §6-29 nor §6-39 assigns a profile-specific ID in 64..=127.
                if (limits::DIAG_INVALID_ID_START..limits::DIAG_INVALID_ID_END_EXCL).contains(&id) {
                    return Err(CipError::InvalidParameter.into());
                }
                SupervisorCommand::PerformDiagnostics(id)
            }
            code => {
                let command = match code {
                    s_service::SUPERVISOR_START => SupervisorCommand::Start,
                    s_service::SUPERVISOR_STOP => SupervisorCommand::Stop,
                    s_service::SUPERVISOR_ABORT => SupervisorCommand::Abort,
                    s_service::SUPERVISOR_RECOVER => SupervisorCommand::Recover,
                    _ => return Self::attribute_service(ctx, request, output),
                };
                ensure_empty(request.data)?;
                command
            }
        };
        let (device, state) = ctx.split();
        let current = state.supervisor.resolve(device)?;
        let target = command.target_state(current)?;
        device.supervisor_command_with_state(command, target)?;
        // A rejected command cannot advance the profile's fallback state.
        state.supervisor = target;
        Ok(0)
    }
}

impl<C: super::Context> AttributeServer<C> for Supervisor {
    const MISSING_ATTRIBUTE: CipError = CipError::PathDestinationUnknown;

    fn supports_attribute(_: &C, _instance: u16, id: u16) -> bool {
        matches!(id, 1..=25 | 99) || devicenet_core::classes::is_vendor_attribute(id)
    }

    fn get_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
        let capabilities = ctx.capabilities();
        let profile = ctx.profile();
        let (device, numeric) = ctx.split();
        match attr_id {
            3..=10 => read_text(device, capabilities, profile, path, output),
            attr::supervisor::EXCEPTION_STATUS => {
                numeric.read_exception_status(device, capabilities, profile, output)
            }
            attr::supervisor::DEVICE_STATUS => {
                let state = numeric.supervisor.resolve(device)?;
                write_value(output, &[state.as_u8()])
            }
            attr::supervisor::EXCEPTION_DETAIL_ALARM
            | attr::supervisor::EXCEPTION_DETAIL_WARNING => {
                if !capabilities.supports_extended_exception() {
                    return Err(CipError::AttributeNotSupported.into());
                }
                read_detail(device, profile, attr_id)?.encode(profile, output)
            }
            _ => super::wire::read(device, numeric, capabilities, profile, path, output),
        }
        .map_err(Into::into)
    }

    fn set_attribute(
        ctx: &mut C,
        instance: u16,
        attr_id: u16,
        data: &[u8],
        _output: &mut [u8],
    ) -> Result<usize, ExplicitError> {
        let path = ObjectPath::attribute(Self::DESCRIPTOR.id, instance, attr_id);
        let capabilities = ctx.capabilities();
        let (device, numeric) = ctx.split();
        match attr_id {
            // Table 5A-35.2. Identity text (3..=8) and status are required Get.
            3..=8 | attr::supervisor::DEVICE_STATUS | attr::supervisor::EXCEPTION_STATUS => {
                Err(CipError::AttributeNotSettable)
            }
            1 | 2 | 9 | 10 | 18..=21 | 23 | 24 | attr::SUBCLASS => {
                super::optional_read_only(device, path)
            }
            attr::supervisor::EXCEPTION_DETAIL_ALARM
            | attr::supervisor::EXCEPTION_DETAIL_WARNING => {
                if capabilities.supports_extended_exception() {
                    Err(CipError::AttributeNotSettable)
                } else {
                    Err(CipError::AttributeNotSupported)
                }
            }
            attr::supervisor::ALARM_ENABLE | attr::supervisor::WARNING_ENABLE => {
                let _ = device.read_standard(path)?;
                let val = decode_bool(data)?;
                write_standard_or_ro(device, path, StandardValue::Bool(val))
            }
            _ => super::wire::write(device, numeric, capabilities, path, data),
        }
        .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alarm_and_warning_use_their_defined_detail_bits() {
        let encode_detail =
            |v: &StandardValue, p, a, out: &mut [u8]| normalize_detail(v, p, a)?.encode(p, out);
        let value =
            StandardValue::ExceptionDetail(ExceptionDetail::emfc([0xff; 2], [0xff; 2], 0xff));
        let raw = StandardValue::bytes(&[2, 0xff, 0xff, 2, 0xff, 0xff, 1, 0xff]).unwrap();
        for value in [&value, &raw] {
            let mut out = [0; 8];
            assert_eq!(encode_detail(value, ProfileKind::Emfc, 13, &mut out), Ok(8));
            assert_eq!(out, [2, 0x5f, 0x7d, 2, 0x3e, 0x0f, 1, 0]);
            assert_eq!(encode_detail(value, ProfileKind::Emfc, 14, &mut out), Ok(8));
            assert_eq!(out, [2, 0x5f, 0x7d, 2, 0x3f, 0x3f, 1, 0]);
        }
        let mut out = [0; 7];
        assert_eq!(encode_detail(&value, ProfileKind::Mfc, 13, &mut out), Ok(7));
        assert_eq!(out, [2, 0x5f, 0x7d, 1, 0x3e, 1, 0xff]);
    }

    #[test]
    fn supervisor_transitions_follow_table_5a_35_12() {
        use SupervisorCommand::{PerformDiagnostics, Recover, Reset, Start, Stop};
        use SupervisorEvent::{IoClosed, IoDataReceived, IoOpened, IoTimedOut};
        use SupervisorState::{
            Abort, CriticalFault, Executing, Idle, SelfTestException, SelfTesting,
        };

        for state in [Idle, Executing, SelfTesting, SelfTestException, Abort] {
            assert_eq!(Reset.target_state(state), Ok(SelfTesting));
            assert_eq!(IoOpened.target_state(state), None);
        }
        for state in [SelfTesting, SelfTestException, Abort, CriticalFault] {
            assert_eq!(IoDataReceived.target_state(state), None);
            assert_eq!(IoClosed.target_state(state), None);
        }
        assert_eq!(IoDataReceived.target_state(Idle), Some(Executing));
        assert_eq!(IoClosed.target_state(Executing), Some(Idle));
        assert_eq!(IoTimedOut.target_state(Executing), Some(Idle));
        assert_eq!(IoTimedOut.target_state(Abort), None);
        assert_eq!(Recover.target_state(Abort), Ok(Idle));
        assert_eq!(Recover.target_state(SelfTestException), Ok(SelfTesting));
        assert_eq!(Recover.target_state(SelfTesting), Ok(SelfTesting));
        assert_eq!(PerformDiagnostics(0).target_state(Abort), Ok(Abort));
        assert_eq!(
            PerformDiagnostics(0).target_state(Executing),
            Ok(SelfTesting)
        );
        assert_eq!(Start.target_state(Idle), Ok(Executing));
        assert_eq!(Stop.target_state(Executing), Ok(Idle));
        assert_eq!(
            Reset.target_state(CriticalFault),
            Err(CipError::ObjectStateConflict)
        );
    }

    #[derive(Default)]
    struct CommandOnly {
        commands: u8,
        writes: u8,
        reject: Option<SupervisorCommand>,
    }

    impl SemiconductorDevice for CommandOnly {
        fn int_inputs(&self) -> Result<crate::IntInputs, CipError> {
            Ok(crate::IntInputs::default())
        }

        fn apply_int_outputs(&mut self, _: crate::IntOutputCommand) -> Result<(), CipError> {
            self.writes += 1;
            Ok(())
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            if Some(command) == self.reject {
                return Err(CipError::ResourceUnavailable);
            }
            self.commands += 1;
            Ok(())
        }
    }

    type Profile = crate::FlowControllerProfile<CommandOnly, 1>;

    fn assert_status(profile: &mut Profile, expected: SupervisorState) {
        use devicenet_core::ObjectDictionary;

        let mut status = [0];
        assert_eq!(
            profile.dispatch(Request::get_attribute(0x30, 1, 11), &mut status),
            Ok(1)
        );
        assert_eq!(status, [expected.as_u8()]);
    }

    #[test]
    fn command_only_profile_commits_only_successful_transitions_and_guards_outputs() {
        use devicenet_core::{ObjectDictionary, ResetKind, protocol::IdentityStatus};

        let mut profile = Profile::new(CommandOnly::default(), DeviceCapabilities::mfc());
        let abort = Request::service(s_service::SUPERVISOR_ABORT, 0x30, 1, &[]);
        let recover = Request::service(s_service::SUPERVISOR_RECOVER, 0x30, 1, &[]);
        assert_eq!(profile.dispatch(abort, &mut []), Ok(0));
        assert_status(&mut profile, SupervisorState::Abort);
        assert_eq!(
            profile.identity_status(),
            IdentityStatus::MAJOR_RECOVERABLE_FAULT
        );
        profile.device_mut().reject = Some(SupervisorCommand::Recover);
        for (req, error) in [
            (abort, CipError::AlreadyInRequestedMode),
            (
                Request::new(
                    s_service::SUPERVISOR_RECOVER,
                    ObjectPath::attribute(0x30, 1, 11),
                    &[],
                ),
                CipError::PathSegmentError,
            ),
            (recover, CipError::ResourceUnavailable),
            (
                Request::set_attribute(4, 7, 3, &[1, 0]),
                CipError::DeviceStateConflict,
            ),
            (
                Request::set_attribute(0x33, 1, 6, &[1, 0]),
                CipError::DeviceStateConflict,
            ),
            (
                Request::set_attribute(0x32, 1, 5, &[1]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::set_attribute(0x31, 1, 4, &[0, 0x14]),
                CipError::ObjectStateConflict,
            ),
            (
                Request::set_attribute(0x31, 1, 3, &[0xca]),
                CipError::ObjectStateConflict,
            ),
        ] {
            assert_eq!(profile.dispatch(req, &mut []), Err(error.into()), "{req:?}");
            assert_status(&mut profile, SupervisorState::Abort);
        }
        assert_eq!(profile.device().commands, 1);
        assert_eq!(profile.device().writes, 0);
        profile.device_mut().reject = None;
        assert_eq!(profile.dispatch(recover, &mut []), Ok(0));
        assert_status(&mut profile, SupervisorState::Idle);
        assert_eq!(profile.write_output_assembly(7, &[1, 0]), Ok(()));
        assert_eq!(profile.device().writes, 1);

        for kind in [ResetKind::PowerCycle, ResetKind::RestoreDefaults] {
            assert_eq!(profile.dispatch(abort, &mut []), Ok(0));
            profile.try_reset_application(kind).unwrap();
            assert_status(&mut profile, SupervisorState::Idle);
        }
    }

    #[test]
    fn command_only_profile_tracks_io_execution_and_keeps_abort_on_close() {
        use devicenet_core::{IoAssemblyPair, ObjectDictionary};

        let mut profile = Profile::new(CommandOnly::default(), DeviceCapabilities::mfc());
        let pair = IoAssemblyPair::new(Some(2), Some(7));
        for expected in [SupervisorState::Idle, SupervisorState::Abort] {
            profile.on_io_open(pair).unwrap();
            assert_status(&mut profile, SupervisorState::Idle);
            profile.io_data_received();
            assert_status(&mut profile, SupervisorState::Executing);
            if expected == SupervisorState::Abort {
                let abort = Request::service(s_service::SUPERVISOR_ABORT, 0x30, 1, &[]);
                profile.dispatch(abort, &mut []).unwrap();
            }
            profile.on_io_close(pair);
            assert_status(&mut profile, expected);
        }
    }

    #[test]
    fn supervisor_state_conversions_round_trip() {
        for (raw, state) in [
            (1u8, SupervisorState::SelfTesting),
            (2, SupervisorState::Idle),
            (3, SupervisorState::SelfTestException),
            (4, SupervisorState::Executing),
            (5, SupervisorState::Abort),
            (6, SupervisorState::CriticalFault),
        ] {
            assert_eq!(SupervisorState::try_from(raw), Ok(state));
            assert_eq!(u8::from(state), raw);
            assert_eq!(state.as_u8(), raw);
        }
        assert_eq!(
            SupervisorState::try_from(0),
            Err(CipError::InvalidAttributeValue)
        );
        assert_eq!(
            SupervisorState::try_from(7),
            Err(CipError::InvalidAttributeValue)
        );
    }

    #[test]
    fn command_attribute_segment_precedes_payload_errors_and_device_type_reflects_actuator() {
        use devicenet_core::ObjectDictionary;

        let mut mfm = crate::FlowControllerProfile::<_, 1>::new(
            CommandOnly::default(),
            DeviceCapabilities::mfc().without_actuator(),
        );
        let mut out = [0u8; 8];
        let len = mfm
            .dispatch(Request::get_attribute(0x30, 1, 3), &mut out)
            .unwrap();
        assert_eq!(out.get(..len), Some(&b"\x03MFM"[..]));

        for (svc, data) in [
            (0x05u8, &[1u8][..]),
            (0x06, &[1]),
            (0x4E, &[]),
            (0x4E, &[1]),
        ] {
            assert_eq!(
                mfm.dispatch(
                    Request::new(svc, ObjectPath::attribute(0x30, 1, 11), data),
                    &mut out
                ),
                Err(CipError::PathSegmentError.into())
            );
        }
    }
}
