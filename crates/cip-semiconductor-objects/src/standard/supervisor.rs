//! S-Device Supervisor (`0x30`, CIP Vol. 1 Ed. 3.37 §5A-35) state model and explicit dispatch.

use core::fmt;

use devicenet_core::objects::write_value;
use devicenet_core::protocol::service;
use devicenet_core::{CipError, Request};

use crate::protocol::{attr, limits, s_service};
use crate::{DeviceCapabilities, SemiconductorDevice, unsupported_instance};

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
    /// `Reset` (`0x05`): reset supervisor state machine to power-up self-test or idle.
    Reset,
    /// `Start` (`0x06`): transition from [`SupervisorState::Idle`] to [`SupervisorState::Executing`].
    Start,
    /// `Stop` (`0x07`): transition from [`SupervisorState::Executing`] to [`SupervisorState::Idle`].
    Stop,
    /// `Abort` (`0x4B`): immediately abort execution and enter [`SupervisorState::Abort`].
    Abort,
    /// `Perform_Diagnostics` (`0x4E`): run standard (`0`) or vendor (`128..=255`) diagnostic test ID (`1..=63` reserved and `64..=127` undefined in device profile).
    PerformDiagnostics(u8),
    /// `Recover` (`0x4C`): recover from `Abort`, `SelfTesting`, or `SelfTestException` to `Idle`.
    Recover,
}

/// I/O lifecycle notifications delivered to [`SemiconductorDevice::supervisor_event`].
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SupervisorEvent {
    /// An explicit or predefined I/O connection was opened.
    IoOpened,
    /// Fresh cyclic/poll I/O output data arrived from the scanner.
    IoDataReceived,
    /// An active I/O connection closed or timed out.
    IoClosed,
}

fn check_supervisor_output_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
    conflict: CipError,
) -> Result<(), CipError> {
    match device.supervisor_state() {
        Ok(state) if state.allows_output_write() => Ok(()),
        Ok(_) => Err(conflict),
        Err(CipError::ResourceUnavailable) => Ok(()),
        Err(err) => Err(err),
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
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::DeviceStateConflict)
}

/// Checks Supervisor state before permitting S-Analog Actuator (`0x32/1/5..=6`) writes.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::ObjectStateConflict`] (`0x0C`) per CIP Vol. 1 §5A-37 & CIP PCTS §4.35.
pub(crate) fn ensure_actuator_writable<D: SemiconductorDevice + ?Sized>(
    device: &D,
) -> Result<(), CipError> {
    check_supervisor_output_writable(device, CipError::ObjectStateConflict)
}

fn validate_supervisor_transition<D: SemiconductorDevice + ?Sized>(
    device: &D,
    command: SupervisorCommand,
) -> Result<(), CipError> {
    let state = match device.supervisor_state() {
        Ok(s) => s,
        Err(CipError::ResourceUnavailable) => return Ok(()),
        Err(err) => return Err(err),
    };
    match command {
        SupervisorCommand::Start => match state {
            SupervisorState::Executing => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Idle => Ok(()),
        },
        SupervisorCommand::Stop => match state {
            SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTesting
            | SupervisorState::SelfTestException
            | SupervisorState::Abort
            | SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            SupervisorState::Executing => Ok(()),
        },
        SupervisorCommand::Abort => match state {
            SupervisorState::Abort => Err(CipError::AlreadyInRequestedMode),
            SupervisorState::SelfTestException | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::SelfTesting | SupervisorState::Idle | SupervisorState::Executing => {
                Ok(())
            }
        },
        SupervisorCommand::Recover => match state {
            SupervisorState::Idle | SupervisorState::Executing | SupervisorState::CriticalFault => {
                Err(CipError::ObjectStateConflict)
            }
            SupervisorState::Abort
            | SupervisorState::SelfTesting
            | SupervisorState::SelfTestException => Ok(()),
        },
        SupervisorCommand::Reset | SupervisorCommand::PerformDiagnostics(_) => match state {
            SupervisorState::CriticalFault => Err(CipError::ObjectStateConflict),
            _ => Ok(()),
        },
    }
}

fn dispatch_supervisor_get<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Result<usize, CipError> {
    ensure_empty(request.data)?;
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::supervisor::DEVICE_STATUS => {
            let state = match device.supervisor_state() {
                Ok(s) => s,
                Err(CipError::ResourceUnavailable) => match device.read_standard(request.path) {
                    Ok(StandardValue::Usint(v)) => SupervisorState::try_from(v)?,
                    Ok(_) => return Err(CipError::InvalidAttributeValue),
                    Err(CipError::AttributeNotSupported) => SupervisorState::Idle,
                    Err(err) => return Err(err),
                },
                Err(err) => return Err(err),
            };
            write_value(output, &[state.as_u8()])
        }
        attr::supervisor::EXCEPTION_DETAIL_ALARM | attr::supervisor::EXCEPTION_DETAIL_WARNING => {
            if !capabilities.supports_extended_exception() {
                return Err(CipError::AttributeNotSupported);
            }
            match device.read_standard(request.path) {
                Ok(val) => val.encode(profile, output),
                Err(CipError::AttributeNotSupported) => {
                    ExceptionDetail::default().encode(profile, output)
                }
                Err(err) => Err(err),
            }
        }
        _ => device.read_standard(request.path)?.encode(profile, output),
    }
}

fn dispatch_supervisor_set<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    capabilities: DeviceCapabilities,
) -> Result<usize, CipError> {
    let attr_id = request
        .path
        .attribute
        .ok_or(CipError::PathDestinationUnknown)?;
    match attr_id {
        attr::supervisor::DEVICE_STATUS | attr::supervisor::EXCEPTION_STATUS => {
            Err(CipError::AttributeNotSettable)
        }
        attr::supervisor::EXCEPTION_DETAIL_ALARM | attr::supervisor::EXCEPTION_DETAIL_WARNING => {
            if capabilities.supports_extended_exception() {
                Err(CipError::AttributeNotSettable)
            } else {
                Err(CipError::AttributeNotSupported)
            }
        }
        attr::supervisor::ALARM_ENABLE | attr::supervisor::WARNING_ENABLE => {
            let _ = device.read_standard(request.path)?;
            let val = decode_bool(request.data)?;
            write_standard_or_ro(device, request.path, StandardValue::Bool(val))
        }
        _ => {
            let val = StandardValue::bytes(request.data)?;
            write_standard_or_ro(device, request.path, val)
        }
    }
}

pub(super) fn dispatch_supervisor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    profile: ProfileKind,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }

    match request.service {
        s_service::SUPERVISOR_RESET => {
            match request.data {
                [] | [0] => {}
                [_] => return Err(CipError::InvalidParameter),
                _ => return Err(CipError::TooMuchData),
            }
            validate_supervisor_transition(device, SupervisorCommand::Reset)?;
            device.supervisor_command(SupervisorCommand::Reset)?;
            Ok(0)
        }
        s_service::SUPERVISOR_START => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Start)?;
            device.supervisor_command(SupervisorCommand::Start)?;
            Ok(0)
        }
        s_service::SUPERVISOR_STOP => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Stop)?;
            device.supervisor_command(SupervisorCommand::Stop)?;
            Ok(0)
        }
        s_service::SUPERVISOR_ABORT => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Abort)?;
            device.supervisor_command(SupervisorCommand::Abort)?;
            Ok(0)
        }
        s_service::SUPERVISOR_RECOVER => {
            ensure_empty(request.data)?;
            validate_supervisor_transition(device, SupervisorCommand::Recover)?;
            device.supervisor_command(SupervisorCommand::Recover)?;
            Ok(0)
        }
        s_service::SUPERVISOR_PERFORM_DIAGNOSTICS => {
            let id = decode_usint(request.data)?;
            // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: IDs 1..=127 are invalid.
            if (limits::DIAG_INVALID_ID_START..limits::DIAG_INVALID_ID_END_EXCL).contains(&id) {
                return Err(CipError::InvalidParameter);
            }
            let cmd = SupervisorCommand::PerformDiagnostics(id);
            validate_supervisor_transition(device, cmd)?;
            device.supervisor_command(cmd)?;
            Ok(0)
        }
        service::GET_ATTRIBUTE_SINGLE => {
            dispatch_supervisor_get(device, request, output, capabilities, profile)
        }
        service::SET_ATTRIBUTE_SINGLE => dispatch_supervisor_set(device, request, capabilities),
        _ => Err(CipError::ServiceNotSupported),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
