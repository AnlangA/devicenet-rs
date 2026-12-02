use core::ffi::c_void;
use devicenet_core::{CipError, ObjectPath};

#[cfg(feature = "mfc")]
use devicenet_mfc as shared;
#[cfg(all(not(feature = "mfc"), feature = "emfc"))]
use devicenet_emfc as shared;

pub(crate) use shared::{
    ExceptionDetail, OutputUpdate, RealOutputUpdate, ShortText, StandardValue, SupervisorCommand,
    SupervisorEvent, SupervisorState,
};

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DnIntOutputUpdate {
    pub fields: u8,
    pub override_mode: u8,
    pub setpoint: i16,
    pub valve: i16,
}

impl From<OutputUpdate> for DnIntOutputUpdate {
    fn from(update: OutputUpdate) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = update.setpoint {
            fields |= 1;
            out.setpoint = sp;
        }
        if let Some(mode) = update.override_mode {
            fields |= 2;
            out.override_mode = mode as u8;
        }
        if let Some(v) = update.valve {
            fields |= 4;
            out.valve = v;
        }
        out.fields = fields;
        out
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DnRealOutputUpdate {
    pub fields: u8,
    pub override_mode: u8,
    pub setpoint: f32,
    pub valve: f32,
}

impl From<RealOutputUpdate> for DnRealOutputUpdate {
    fn from(update: RealOutputUpdate) -> Self {
        let mut fields = 0u8;
        let mut out = Self::default();
        if let Some(sp) = update.setpoint {
            fields |= 1;
            out.setpoint = sp;
        }
        if let Some(mode) = update.override_mode {
            fields |= 2;
            out.override_mode = mode as u8;
        }
        if let Some(v) = update.valve {
            fields |= 4;
            out.valve = v;
        }
        out.fields = fields;
        out
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnStandardKey {
    pub class_id: u16,
    pub instance_id: u16,
    pub attribute_id: u16,
}

impl TryFrom<ObjectPath> for DnStandardKey {
    type Error = CipError;

    fn try_from(path: ObjectPath) -> Result<Self, Self::Error> {
        Ok(Self {
            class_id: path.class,
            instance_id: path.instance,
            attribute_id: path.attribute.ok_or(CipError::AttributeNotSupported)?,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct DnStandardValue {
    pub kind: u8,
    pub len: u8,
    pub number: u16,
    pub signed_val: i32,
    pub unsigned_val: u32,
    pub real_val: f32,
    pub bytes: [u8; 64],
}

impl Default for DnStandardValue {
    fn default() -> Self {
        Self {
            kind: 0,
            len: 0,
            number: 0,
            signed_val: 0,
            unsigned_val: 0,
            real_val: 0.0,
            bytes: [0; 64],
        }
    }
}

impl DnStandardValue {
    pub(crate) fn decode(&self) -> Result<StandardValue, CipError> {
        match self.kind {
            1 if self.number <= 1 => Ok(StandardValue::Bool(self.number != 0)),
            2 => Ok(StandardValue::Usint(
                u8::try_from(self.number).map_err(|_| CipError::InvalidAttributeValue)?,
            )),
            3 => Ok(StandardValue::Uint(self.number)),
            4 => {
                let slice = self
                    .bytes
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                let text = core::str::from_utf8(slice)
                    .map_err(|_| CipError::InvalidAttributeValue)?;
                Ok(StandardValue::ShortString(ShortText::new(text)?))
            }
            5 => {
                if self.len != 5 {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::ExceptionDetail(ExceptionDetail {
                    common: [self.bytes[0], self.bytes[1]],
                    device: [self.bytes[2], self.bytes[3]],
                    manufacturer: self.bytes[4],
                }))
            }
            6 => Ok(StandardValue::Udint(self.unsigned_val)),
            7 => Ok(StandardValue::Int(
                i16::try_from(self.signed_val).map_err(|_| CipError::InvalidAttributeValue)?,
            )),
            8 => Ok(StandardValue::Dint(self.signed_val)),
            9 => {
                if !self.real_val.is_finite() {
                    return Err(CipError::InvalidAttributeValue);
                }
                Ok(StandardValue::Real(self.real_val))
            }
            10 => {
                let slice = self
                    .bytes
                    .get(..usize::from(self.len))
                    .ok_or(CipError::InvalidAttributeValue)?;
                StandardValue::bytes(slice)
            }
            _ => Err(CipError::InvalidAttributeValue),
        }
    }
}

impl From<StandardValue> for DnStandardValue {
    fn from(value: StandardValue) -> Self {
        let mut out = Self::default();
        match value {
            StandardValue::Bool(v) => {
                out.kind = 1;
                out.number = u16::from(v);
            }
            StandardValue::Usint(v) => {
                out.kind = 2;
                out.number = u16::from(v);
            }
            StandardValue::Uint(v) => {
                out.kind = 3;
                out.number = v;
            }
            StandardValue::ShortString(text) => {
                out.kind = 4;
                let b = text.as_bytes();
                out.len = b.len() as u8;
                out.bytes[..b.len()].copy_from_slice(b);
            }
            StandardValue::ExceptionDetail(detail) => {
                out.kind = 5;
                out.len = 5;
                out.bytes[..5].copy_from_slice(&[
                    detail.common[0],
                    detail.common[1],
                    detail.device[0],
                    detail.device[1],
                    detail.manufacturer,
                ]);
            }
            StandardValue::Udint(v) => {
                out.kind = 6;
                out.unsigned_val = v;
            }
            StandardValue::Int(v) => {
                out.kind = 7;
                out.signed_val = i32::from(v);
            }
            StandardValue::Dint(v) => {
                out.kind = 8;
                out.signed_val = v;
            }
            StandardValue::Real(v) => {
                out.kind = 9;
                out.real_val = v;
            }
            StandardValue::Bytes { len, data } => {
                out.kind = 10;
                let n = usize::from(len).min(data.len());
                out.len = n as u8;
                out.bytes[..n].copy_from_slice(&data[..n]);
            }
        }
        out
    }
}

pub(crate) type ReadStandardFn =
    unsafe extern "C" fn(*mut c_void, DnStandardKey, *mut DnStandardValue) -> u8;
pub(crate) type WriteStandardFn =
    unsafe extern "C" fn(*mut c_void, DnStandardKey, *const DnStandardValue) -> u8;
pub(crate) type SupervisorStateFn = unsafe extern "C" fn(*mut c_void, *mut u8) -> u8;
pub(crate) type SupervisorCommandFn = unsafe extern "C" fn(*mut c_void, u8, u8, u8) -> u8;
pub(crate) type SupervisorIoStateFn = unsafe extern "C" fn(*mut c_void, u8);
pub(crate) type IdentityStatusFn = unsafe extern "C" fn(*mut c_void) -> u16;
pub(crate) type ResetApplicationFn = unsafe extern "C" fn(*mut c_void, u8);

pub(crate) fn application_result(code: u8) -> Result<(), CipError> {
    match code {
        0 => Ok(()),
        1 => Err(CipError::ResourceUnavailable),
        2 => Err(CipError::InvalidAttributeValue),
        c if c & 0x80 != 0 => {
            Err(CipError::from_code(c & 0x7f).unwrap_or(CipError::ResourceUnavailable))
        }
        _ => Err(CipError::ResourceUnavailable),
    }
}

pub(crate) fn supervisor_command_args(cmd: SupervisorCommand) -> (u8, u8, u8) {
    match cmd {
        SupervisorCommand::Reset => (0, 0, SupervisorState::Idle as u8),
        SupervisorCommand::Start => (1, 0, SupervisorState::Executing as u8),
        SupervisorCommand::Stop => (2, 0, SupervisorState::Idle as u8),
        SupervisorCommand::Abort => (3, 0, SupervisorState::Abort as u8),
        SupervisorCommand::Recover => (4, 0, SupervisorState::Idle as u8),
        SupervisorCommand::PerformDiagnostics(id) => (5, id, SupervisorState::SelfTesting as u8),
    }
}

pub(crate) fn supervisor_event_state(event: SupervisorEvent) -> Option<u8> {
    match event {
        SupervisorEvent::IoOpened => Some(SupervisorState::Executing as u8),
        SupervisorEvent::IoDataReceived => None,
        SupervisorEvent::IoClosed => Some(SupervisorState::Idle as u8),
    }
}
