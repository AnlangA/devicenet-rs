use devicenet_core::{CipError, ObjectPath, Request};

use crate::{DeviceCapabilities, SemiconductorDevice, unsupported_instance};

/// Device profile shortcut for MFC (`1` sensor) vs EMFC (`3` sensors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileKind {
    Mfc,
    Emfc,
}

impl ProfileKind {
    /// Returns the number of S-Analog Sensor (`0x31`) instances for this profile.
    #[must_use]
    pub const fn sensors(self) -> u16 {
        match self {
            Self::Mfc => 1,
            Self::Emfc => 3,
        }
    }
}

/// Fixed-capacity CIP `SHORT_STRING` payload (`1`-byte length + up to `64` UTF-8 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortText {
    len: u8,
    bytes: [u8; Self::MAX_LEN],
}

impl ShortText {
    pub const MAX_LEN: usize = 64;

    /// Empty `ShortText`.
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            len: 0,
            bytes: [0; Self::MAX_LEN],
        }
    }

    /// Creates a `ShortText` from a string slice, rejecting strings longer than `64` bytes.
    pub fn new(text: &str) -> Result<Self, CipError> {
        let raw = text.as_bytes();
        if raw.len() > Self::MAX_LEN {
            return Err(CipError::InvalidAttributeValue);
        }
        let mut out = Self::empty();
        out.len = raw.len() as u8;
        out.bytes[..raw.len()].copy_from_slice(raw);
        Ok(out)
    }

    /// Returns the raw byte slice.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    /// Returns the text slice if valid UTF-8.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        core::str::from_utf8(self.as_bytes()).ok()
    }

    /// Encodes as a CIP `SHORT_STRING` (`[len, bytes...]`).
    pub fn encode(&self, output: &mut [u8]) -> Result<usize, CipError> {
        let total = 1 + self.len as usize;
        if output.len() < total {
            return Err(CipError::ReplyDataTooLarge);
        }
        output[0] = self.len;
        output[1..total].copy_from_slice(self.as_bytes());
        Ok(total)
    }
}

impl Default for ShortText {
    fn default() -> Self {
        Self::empty()
    }
}

/// CIP Vol. 1 §5A-35.3 `Exception_Detail_Alarm` / `Exception_Detail_Warning` payload.
///
/// Encodes as 3 counted byte blocks:
/// - MFC (`sensors == 1`): `[2, c0, c1, 1, d0, 1, m0]` (`7` bytes)
/// - EMFC (`sensors >= 3`): `[2, c0, c1, 2, d0, d1, 1, m0]` (`8` bytes)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExceptionDetail {
    pub common: [u8; 2],
    pub device: [u8; 2],
    pub manufacturer: u8,
}

impl ExceptionDetail {
    /// Builds an MFC exception detail record (`1` device exception byte).
    #[must_use]
    pub const fn mfc(common: [u8; 2], device: u8, manufacturer: u8) -> Self {
        Self {
            common,
            device: [device, 0],
            manufacturer,
        }
    }

    /// Builds an EMFC exception detail record (`2` device exception bytes).
    #[must_use]
    pub const fn emfc(common: [u8; 2], device: [u8; 2], manufacturer: u8) -> Self {
        Self {
            common,
            device,
            manufacturer,
        }
    }

    /// Encodes the exception detail structure for `sensors` (`1` -> 7 bytes, `>= 3` -> 8 bytes).
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        let device_len = if sensors >= 3 { 2 } else { 1 };
        let total = 3 + (1 + device_len) + 2;
        if output.len() < total {
            return Err(CipError::ReplyDataTooLarge);
        }
        output[0] = 2;
        output[1] = self.common[0];
        output[2] = self.common[1];
        output[3] = device_len as u8;
        output[4] = self.device[0];
        let mut cursor = 5;
        if device_len == 2 {
            output[cursor] = self.device[1];
            cursor += 1;
        }
        output[cursor] = 1;
        output[cursor + 1] = self.manufacturer;
        Ok(total)
    }
}

/// Typed CIP attribute value exchanged with [`SemiconductorDevice::read_standard`] and
/// [`SemiconductorDevice::write_standard`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StandardValue {
    Bool(bool),
    Usint(u8),
    Uint(u16),
    Udint(u32),
    Int(i16),
    Dint(i32),
    Real(f32),
    ShortString(ShortText),
    ExceptionDetail(ExceptionDetail),
    Bytes { len: u8, data: [u8; 32] },
}

impl StandardValue {
    /// Constructs a raw `Bytes` payload (up to 32 bytes).
    pub fn bytes(slice: &[u8]) -> Result<Self, CipError> {
        if slice.len() > 32 {
            return Err(CipError::TooMuchData);
        }
        let mut data = [0u8; 32];
        data[..slice.len()].copy_from_slice(slice);
        Ok(Self::Bytes {
            len: slice.len() as u8,
            data,
        })
    }

    /// Encodes the value in CIP little-endian wire format.
    pub fn encode(&self, sensors: u16, output: &mut [u8]) -> Result<usize, CipError> {
        match *self {
            Self::Bool(v) => write_slice(output, &[u8::from(v)]),
            Self::Usint(v) => write_slice(output, &[v]),
            Self::Uint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Udint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Int(v) => write_slice(output, &v.to_le_bytes()),
            Self::Dint(v) => write_slice(output, &v.to_le_bytes()),
            Self::Real(v) => write_slice(output, &v.to_le_bytes()),
            Self::ShortString(text) => text.encode(output),
            Self::ExceptionDetail(detail) => detail.encode(sensors, output),
            Self::Bytes { len, ref data } => write_slice(output, &data[..len as usize]),
        }
    }
}

/// S-Device Supervisor (`0x30/1/11`) state machine states (CIP Vol. 1 §5A-35.2).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupervisorState {
    SelfTesting = 1,
    #[default]
    Idle = 2,
    SelfTestException = 3,
    Executing = 4,
    Abort = 5,
    CriticalFault = 6,
}

impl SupervisorState {
    /// Decodes a raw `USINT` supervisor state.
    pub const fn from_raw(value: u8) -> Result<Self, CipError> {
        match value {
            1 => Ok(Self::SelfTesting),
            2 => Ok(Self::Idle),
            3 => Ok(Self::SelfTestException),
            4 => Ok(Self::Executing),
            5 => Ok(Self::Abort),
            6 => Ok(Self::CriticalFault),
            _ => Err(CipError::InvalidAttributeValue),
        }
    }

    /// Returns `true` if explicit output writes (setpoint / override / actuator) are allowed.
    #[must_use]
    pub const fn allows_output_write(self) -> bool {
        matches!(self, Self::Idle | Self::Executing)
    }
}

/// Explicit service commands targeting S-Device Supervisor (`0x30/1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorCommand {
    Reset,
    Start,
    Stop,
    Abort,
    PerformDiagnostics(u8),
    Recover,
}

/// I/O lifecycle notifications delivered to [`SemiconductorDevice::supervisor_event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupervisorEvent {
    IoOpened,
    IoDataReceived,
    IoClosed,
}

/// Notifies the device that an I/O connection has opened.
pub fn notify_io_opened<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoOpened);
}

/// Notifies the device that fresh I/O output data was received.
pub fn notify_io_data<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoDataReceived);
}

/// Notifies the device that an I/O connection has closed.
pub fn notify_io_closed<D: SemiconductorDevice + ?Sized>(device: &mut D) {
    let _ = device.supervisor_event(SupervisorEvent::IoClosed);
}

/// Returns `true` if the path/service belongs to the S-series objects (`0x30..=0x34`)
/// enabled under `capabilities` and `sensors`.
#[must_use]
pub const fn standard_declares(
    path: ObjectPath,
    service: u8,
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> bool {
    let _ = service;
    match path.class {
        0x30 => path.instance <= 1,
        0x31 => path.instance <= sensors,
        0x32 => capabilities.actuator && path.instance <= 1,
        0x33 => path.instance <= 1,
        0x34 => capabilities.gas_calibration && path.instance <= 1,
        _ => false,
    }
}

/// Checks Supervisor state before permitting an explicit setpoint/override/actuator write.
///
/// Rejects `SelfTesting`, `SelfTestException`, `Abort`, and `CriticalFault` with
/// [`CipError::DeviceStateConflict`] (`0x10`). Allows `Idle`, `Executing`, or devices
/// that return [`CipError::ResourceUnavailable`] (not tracking supervisor state).
pub fn ensure_output_writable<D: SemiconductorDevice + ?Sized>(device: &D) -> Result<(), CipError> {
    match device.supervisor_state() {
        Ok(state) if state.allows_output_write() => Ok(()),
        Ok(_) => Err(CipError::DeviceStateConflict),
        Err(CipError::ResourceUnavailable) => Ok(()),
        Err(err) => Err(err),
    }
}

/// Dispatches Class `0` attributes (`1`, `2`, `3`, `99`) and S-Gas Calibration Class
/// service `0x4B` (`Gas_List`), plus non-numeric instance services for `0x30..=0x34`.
///
/// Numeric attributes (`Data_Type` attr `3`, `Value`/`Setpoint` attr `6`, `Override` attr `5`
/// on `0x32`, and `Exception_Status` `0x30/1/12`) are handled by [`crate::NumericState`]
/// before delegating here.
pub fn dispatch_standard<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    let capabilities = device.capabilities();
    if !class_supported(request.path.class, capabilities) {
        return Err(CipError::ObjectDoesNotExist);
    }

    if request.path.instance == 0 {
        return dispatch_class0(device, request, output, sensors);
    }

    match request.path.class {
        0x30 => dispatch_supervisor(device, request, output, capabilities, sensors),
        0x31 => dispatch_sensor(device, request, output, capabilities, sensors),
        0x32 => dispatch_actuator(device, request, output),
        0x33 => dispatch_controller(device, request, output, sensors),
        0x34 => dispatch_gas_calibration(device, request, output, sensors),
        _ => Err(CipError::ObjectDoesNotExist),
    }
}

const fn class_supported(class: u16, capabilities: DeviceCapabilities) -> bool {
    match class {
        0x30 | 0x31 | 0x33 => true,
        0x32 => capabilities.actuator,
        0x34 => capabilities.gas_calibration,
        _ => false,
    }
}

pub(crate) const fn attr_path(class: u16, instance: u16, attribute: u16) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute: Some(attribute),
    }
}

fn dispatch_class0<D: SemiconductorDevice + ?Sized>(
    device: &D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.class == 0x34 && request.service == 0x4B {
        if !request.data.is_empty() {
            return Err(CipError::TooMuchData);
        }
        return match device.read_standard(attr_path(0x34, 0, 0x4B)) {
            Ok(value) => value.encode(sensors, output),
            Err(CipError::AttributeNotSupported) => write_slice(output, &0u16.to_le_bytes()),
            Err(err) => Err(err),
        };
    }

    match request.service {
        0x0E => {
            if !request.data.is_empty() {
                return Err(CipError::TooMuchData);
            }
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            let value = match (request.path.class, attr) {
                (0x30, 1) => StandardValue::Uint(2),
                (0x31..=0x34, 1) => StandardValue::Uint(1),
                (0x31, 2 | 3) => StandardValue::Uint(sensors),
                (0x30 | 0x32 | 0x33 | 0x34, 2 | 3) => StandardValue::Uint(1),
                (0x30..=0x34, 99) => StandardValue::Uint(0),
                _ => device.read_standard(request.path)?,
            };
            value.encode(sensors, output)
        }
        // CIP PCTS §4.0.1 / §4.33..4.37: Class 0 SET and other services return ServiceNotSupported.
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_supervisor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }

    match request.service {
        0x05 => {
            if request.data.len() > 1 {
                return Err(CipError::TooMuchData);
            }
            device.supervisor_command(SupervisorCommand::Reset)?;
            Ok(0)
        }
        0x4B => {
            ensure_empty(request.data)?;
            device.supervisor_command(SupervisorCommand::Start)?;
            Ok(0)
        }
        0x4C => {
            ensure_empty(request.data)?;
            device.supervisor_command(SupervisorCommand::Stop)?;
            Ok(0)
        }
        0x4D => {
            ensure_empty(request.data)?;
            device.supervisor_command(SupervisorCommand::Abort)?;
            Ok(0)
        }
        0x4E => {
            if request.data.is_empty() {
                return Err(CipError::NotEnoughData);
            }
            if request.data.len() > 1 {
                return Err(CipError::TooMuchData);
            }
            let id = request.data[0];
            // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: IDs 1..=127 are invalid.
            if (1..128).contains(&id) {
                return Err(CipError::InvalidParameter);
            }
            device.supervisor_command(SupervisorCommand::PerformDiagnostics(id))?;
            Ok(0)
        }
        0x4F => {
            ensure_empty(request.data)?;
            device.supervisor_command(SupervisorCommand::Recover)?;
            Ok(0)
        }
        0x0E => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                11 => {
                    let state = match device.supervisor_state() {
                        Ok(s) => s as u8,
                        Err(CipError::ResourceUnavailable) => {
                            match device.read_standard(request.path) {
                                Ok(StandardValue::Usint(v)) => v,
                                Ok(_) => return Err(CipError::InvalidAttributeValue),
                                Err(CipError::AttributeNotSupported) => SupervisorState::Idle as u8,
                                Err(err) => return Err(err),
                            }
                        }
                        Err(err) => return Err(err),
                    };
                    write_slice(output, &[state])
                }
                13 | 14 => {
                    if !capabilities.extended_exception {
                        return Err(CipError::AttributeNotSupported);
                    }
                    match device.read_standard(request.path) {
                        Ok(val) => val.encode(sensors, output),
                        Err(CipError::AttributeNotSupported) => {
                            ExceptionDetail::default().encode(sensors, output)
                        }
                        Err(err) => Err(err),
                    }
                }
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        0x10 => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                3..=7 | 9..=14 => Err(CipError::AttributeNotSettable),
                15 | 16 => {
                    let val = decode_bool(request.data)?;
                    device.write_standard(request.path, StandardValue::Bool(val))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    match device.write_standard(request.path, val) {
                        Ok(()) => Ok(0),
                        Err(CipError::AttributeNotSupported) => Err(CipError::AttributeNotSettable),
                        Err(err) => Err(err),
                    }
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_sensor<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    capabilities: DeviceCapabilities,
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance > sensors {
        return Err(unsupported_instance(request.path.instance));
    }

    match request.service {
        0x0E => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                35 => {
                    if !capabilities.gas_calibration {
                        return Err(CipError::AttributeNotSupported);
                    }
                    match device.read_standard(request.path) {
                        Ok(val) => val.encode(sensors, output),
                        Err(CipError::AttributeNotSupported) => write_slice(output, &[0]),
                        Err(err) => Err(err),
                    }
                }
                99 => {
                    if request.path.instance == 1 {
                        write_slice(output, &1u16.to_le_bytes())
                    } else {
                        Err(CipError::AttributeNotSupported)
                    }
                }
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        0x10 => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                35 => {
                    if !capabilities.gas_calibration {
                        return Err(CipError::AttributeNotSupported);
                    }
                    let id = decode_usint(request.data)?;
                    if id > 1 {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    if id == 1 {
                        let gas_sensor =
                            match device.read_standard(attr_path(0x34, 1, 3)) {
                                Ok(StandardValue::Usint(s)) => s,
                                Ok(_) => return Err(CipError::InvalidAttributeValue),
                                Err(CipError::AttributeNotSupported) => 1,
                                Err(err) => return Err(err),
                            };
                        if u16::from(gas_sensor) != request.path.instance {
                            return Err(CipError::ObjectStateConflict);
                        }
                    }
                    match device.write_standard(request.path, StandardValue::Usint(id)) {
                        Ok(()) | Err(CipError::AttributeNotSupported) => Ok(0),
                        Err(err) => Err(err),
                    }
                }
                99 => Err(CipError::AttributeNotSettable),
                4 => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_actuator<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        0x0E => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if attr == 99 {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(1, output)
        }
        0x10 => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                99 => Err(CipError::AttributeNotSettable),
                4 => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_controller<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        0x0E => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            if attr == 99 {
                return Err(CipError::AttributeNotSupported);
            }
            device.read_standard(request.path)?.encode(sensors, output)
        }
        0x10 => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                99 => Err(CipError::AttributeNotSettable),
                4 => {
                    let units = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(units))?;
                    Ok(0)
                }
                5 => {
                    let mode = decode_usint(request.data)?;
                    device.write_standard(request.path, StandardValue::Usint(mode))?;
                    Ok(0)
                }
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

fn dispatch_gas_calibration<D: SemiconductorDevice + ?Sized>(
    device: &mut D,
    request: Request<'_>,
    output: &mut [u8],
    sensors: u16,
) -> Result<usize, CipError> {
    if request.path.instance != 1 {
        return Err(unsupported_instance(request.path.instance));
    }
    match request.service {
        0x0E => {
            ensure_empty(request.data)?;
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                3 => match device.read_standard(request.path) {
                    Ok(val) => val.encode(sensors, output),
                    Err(CipError::AttributeNotSupported) => write_slice(output, &[1]),
                    Err(err) => Err(err),
                },
                99 => Err(CipError::AttributeNotSupported),
                _ => device.read_standard(request.path)?.encode(sensors, output),
            }
        }
        0x10 => {
            let attr = request
                .path
                .attribute
                .ok_or(CipError::PathDestinationUnknown)?;
            match attr {
                3 => {
                    let sensor = decode_usint(request.data)?;
                    if sensor == 0 || u16::from(sensor) > sensors {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    device.write_standard(request.path, StandardValue::Usint(sensor))?;
                    Ok(0)
                }
                4 => {
                    let std_id = decode_uint(request.data)?;
                    device.write_standard(request.path, StandardValue::Uint(std_id))?;
                    Ok(0)
                }
                5 => {
                    if request.data.len() < 4 {
                        return Err(CipError::NotEnoughData);
                    }
                    if request.data.len() > 4 {
                        return Err(CipError::TooMuchData);
                    }
                    let val = f32::from_le_bytes([
                        request.data[0],
                        request.data[1],
                        request.data[2],
                        request.data[3],
                    ]);
                    if !val.is_finite() {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    device.write_standard(request.path, StandardValue::Real(val))?;
                    Ok(0)
                }
                99 => Err(CipError::AttributeNotSettable),
                _ => {
                    let val = StandardValue::bytes(request.data)?;
                    device.write_standard(request.path, val)?;
                    Ok(0)
                }
            }
        }
        _ => Err(CipError::ServiceNotSupported),
    }
}

pub(crate) fn ensure_empty(data: &[u8]) -> Result<(), CipError> {
    if data.is_empty() {
        Ok(())
    } else {
        Err(CipError::TooMuchData)
    }
}

pub(crate) fn decode_usint(data: &[u8]) -> Result<u8, CipError> {
    if data.is_empty() {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > 1 {
        return Err(CipError::TooMuchData);
    }
    Ok(data[0])
}

pub(crate) fn decode_bool(data: &[u8]) -> Result<bool, CipError> {
    let raw = decode_usint(data)?;
    match raw {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(CipError::InvalidAttributeValue),
    }
}

pub(crate) fn decode_uint(data: &[u8]) -> Result<u16, CipError> {
    if data.len() < 2 {
        return Err(CipError::NotEnoughData);
    }
    if data.len() > 2 {
        return Err(CipError::TooMuchData);
    }
    Ok(u16::from_le_bytes([data[0], data[1]]))
}

pub(crate) fn write_slice(output: &mut [u8], src: &[u8]) -> Result<usize, CipError> {
    if output.len() < src.len() {
        return Err(CipError::ReplyDataTooLarge);
    }
    output[..src.len()].copy_from_slice(src);
    Ok(src.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntInputs, OutputUpdate};

    struct TestDevice {
        caps: DeviceCapabilities,
        state: SupervisorState,
        last_diag: Option<u8>,
        gas_sensor: u8,
        gas_cal_inst: u8,
    }

    impl Default for TestDevice {
        fn default() -> Self {
            Self {
                caps: DeviceCapabilities::emfc(),
                state: SupervisorState::Idle,
                last_diag: None,
                gas_sensor: 1,
                gas_cal_inst: 0,
            }
        }
    }

    impl SemiconductorDevice for TestDevice {
        fn capabilities(&self) -> DeviceCapabilities {
            self.caps
        }

        fn int_inputs(&self) -> IntInputs {
            IntInputs::default()
        }

        fn apply_int_outputs(&mut self, _update: OutputUpdate) -> Result<(), CipError> {
            Ok(())
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            Ok(self.state)
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            if let SupervisorCommand::PerformDiagnostics(id) = command {
                self.last_diag = Some(id);
            }
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            match (path.class, path.instance, path.attribute) {
                (0x34, 0, Some(0x4B)) => {
                    // Two gas codes: 0x0001 and 0x0007
                    StandardValue::bytes(&[2, 0, 1, 0, 7, 0])
                }
                (0x34, 1, Some(3)) => Ok(StandardValue::Usint(self.gas_sensor)),
                (0x31, 1..=3, Some(35)) => Ok(StandardValue::Usint(self.gas_cal_inst)),
                (0x30, 1, Some(13)) => Ok(StandardValue::ExceptionDetail(ExceptionDetail::emfc(
                    [0x01, 0x02],
                    [0x03, 0x04],
                    0x05,
                ))),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            match (path.class, path.instance, path.attribute, value) {
                (0x34, 1, Some(3), StandardValue::Usint(s)) => {
                    self.gas_sensor = s;
                    Ok(())
                }
                (0x31, 1..=3, Some(35), StandardValue::Usint(id)) => {
                    self.gas_cal_inst = id;
                    Ok(())
                }
                _ => Err(CipError::AttributeNotSupported),
            }
        }
    }

    fn inst_path(class: u16, instance: u16) -> ObjectPath {
    ObjectPath {
        class,
        instance,
        attribute: None,
    }
}

fn get_attr(dev: &mut TestDevice, class: u16, inst: u16, attr: u16, sensors: u16) -> Result<[u8; 32], (CipError, usize)> {
        let mut out = [0u8; 32];
        let req = Request {
            service: 0x0E,
            path: attr_path(class, inst, attr),
            data: &[],
        };
        match dispatch_standard(dev, req, &mut out, sensors) {
            Ok(len) => {
                let mut copy = [0u8; 32];
                copy[..len].copy_from_slice(&out[..len]);
                if len == 0 {
                    Err((CipError::VendorSpecificError, 0))
                } else {
                    Ok(copy)
                }
            }
            Err(e) => Err((e, 0)),
        }
    }

    #[test]
    fn class0_attributes_across_s_series_match_cip_pcts() {
        let mut dev = TestDevice::default();
        let expected = [
            (0x30u16, 2u16, 1u16, 1u16),
            (0x31, 1, 3, 3),
            (0x32, 1, 1, 1),
            (0x33, 1, 1, 1),
            (0x34, 1, 1, 1),
        ];
        for (class, rev, max_inst, num_inst) in expected {
            let mut out = [0u8; 8];
            for (attr, want) in [(1, rev), (2, max_inst), (3, num_inst), (99, 0)] {
                let len = dispatch_standard(
                    &mut dev,
                    Request {
                        service: 0x0E,
                        path: attr_path(class, 0, attr),
                        data: &[],
                    },
                    &mut out,
                    3,
                )
                .unwrap();
                assert_eq!(len, 2);
                assert_eq!(u16::from_le_bytes([out[0], out[1]]), want);
            }
            // SET on Class 0 returns ServiceNotSupported (0x08) per CIP PCTS §4.0.1.
            let set_err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(class, 0, 1),
                    data: &[1, 0],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(set_err, CipError::ServiceNotSupported);
        }
        // Sensor 1 has Subclass 1, Sensor 2/3 do not.
        let sub1 = get_attr(&mut dev, 0x31, 1, 99, 3).unwrap();
        assert_eq!(&sub1[..2], &1u16.to_le_bytes());
        assert_eq!(
            get_attr(&mut dev, 0x31, 2, 99, 3).unwrap_err().0,
            CipError::AttributeNotSupported
        );
    }

    #[test]
    fn perform_diagnostics_validates_id_range() {
        // CIP Vol. 1 §5A-35.4.5 / CIP PCTS §4.33: 1..=127 => InvalidParameter (0x20); 0 and 128..=255 valid.
        let mut dev = TestDevice::default();
        let mut out = [0u8; 8];
        for invalid in [1u8, 2, 64, 127] {
            let err = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[invalid],
                },
                &mut out,
                3,
            )
            .unwrap_err();
            assert_eq!(err, CipError::InvalidParameter);
        }
        for valid in [0u8, 128, 200, 255] {
            let len = dispatch_standard(
                &mut dev,
                Request {
                    service: 0x4E,
                    path: inst_path(0x30, 1),
                    data: &[valid],
                },
                &mut out,
                3,
            )
            .unwrap();
            assert_eq!(len, 0);
            assert_eq!(dev.last_diag, Some(valid));
        }
    }

    #[test]
    fn gas_calibration_list_and_sensor_attr35_cross_validation() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 32];
        // Class service 0x4B Gas_List on 0x34/0
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x4B,
                path: inst_path(0x34, 0),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(&out[..len], &[2, 0, 1, 0, 7, 0]);

        // 0x34/1/3 rejects sensor 0 or > sensors
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x34, 1, 3),
                    data: &[4],
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
        // Works for sensor 2 when sensors == 3
        dispatch_standard(
            &mut dev,
            Request {
                service: 0x10,
                path: attr_path(0x34, 1, 3),
                data: &[2],
            },
            &mut out,
            3,
        )
        .unwrap();

        // Sensor 1 attr 35 cannot select cal instance 1 while 0x34/1/3 == 2
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 1, 35),
                    data: &[1],
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::ObjectStateConflict
        );
        // Sensor 2 attr 35 CAN select cal instance 1 while 0x34/1/3 == 2
        dispatch_standard(
            &mut dev,
            Request {
                service: 0x10,
                path: attr_path(0x31, 2, 35),
                data: &[1],
            },
            &mut out,
            3,
        )
        .unwrap();
        // Invalid calibration instance ID (> 1) rejected
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x10,
                    path: attr_path(0x31, 2, 35),
                    data: &[2],
                },
                &mut out,
                3,
            )
            .unwrap_err(),
            CipError::InvalidAttributeValue
        );
    }

    #[test]
    fn extended_exception_gated_on_capability() {
        let mut dev = TestDevice::default();
        let mut out = [0u8; 16];
        let len = dispatch_standard(
            &mut dev,
            Request {
                service: 0x0E,
                path: attr_path(0x30, 1, 13),
                data: &[],
            },
            &mut out,
            3,
        )
        .unwrap();
        assert_eq!(&out[..len], &[2, 1, 2, 2, 3, 4, 1, 5]);

        dev.caps.extended_exception = false;
        assert_eq!(
            dispatch_standard(
                &mut dev,
                Request {
                    service: 0x0E,
                    path: attr_path(0x30, 1, 13),
                    data: &[],
                },
                &mut out,
                1,
            )
            .unwrap_err(),
            CipError::AttributeNotSupported
        );
    }
}
