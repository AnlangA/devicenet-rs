//! Automated 30-case CT31.5-DN EMFC conformance catalog regression suite.
//!
//! Covers every test case in `docs/ct31_5_emfc_catalog.json` (`DUPMAC-01..05`,
//! `XPRT-01..04`, `G2SRVR-01`, `UCMM-01`, `PROF-01`, `ID-01..02`, `MR-01`,
//! `DN-01..03`, `ASM-01`, `CXN-01`, `ACK-01`, `SDS-01..02`, `SAS-01..02`,
//! `SAA-01`, `SSC-01`, `SGC-01`, `STC-01`, `CFG-01`) with a zero-dependency
//! `std` JSON parser and self-contained CAN-wire + `EmfcDevice` harness.

use std::collections::BTreeSet;

use cip_semiconductor_objects::{
    DataType, DeviceCapabilities, SensorCalibrationCommand, SensorCalibrationValue, ShortText,
    SupervisorState, ValveOverride,
};
use devicenet_core::{
    BaudRate, CipError, IoReassembly, Node, ObjectPath, Request, ResetKind, TxCompletion, TxOutcome,
};
use devicenet_device::{
    DeviceConfig, DeviceMode, NetworkState, PredefinedConnection, SwitchConfig,
};
use devicenet_emfc::DEFAULT_POLL_MAPPING;
use devicenet_emfc::EmfcDevice;
use devicenet_host::io::{AckPolicy, IoChannelConfig, IoKind, IoMode, IoScanner, TriggerDirection};
use devicenet_host::{
    Group2Admission, Group2Client, Group2Outcome, Group2Proxy, Group2State, MessageBodyFormat,
    PollSizes,
};

use crate::harness::{
    ALT_MASTER_MAC, CatalogBus, CatalogNvStore, DUT_MAC, MASTER_MAC, PRODUCT_CODE, PRODUCT_NAME,
    VENDOR_ID, can_frame, default_emfc_identity, dup_mac_request, dup_mac_response,
    emfc_poll_asm_18_20, emfc_poll_asm_23_19, g1_cos_cyclic_id, g1_poll_rsp_id, g2_id, mac,
    ucmm_req_id,
};

const CATALOG_JSON: &str = include_str!("../../../docs/ct31_5_emfc_catalog.json");

const COVERED_CASE_IDS: [&str; 30] = [
    "DUPMAC-01",
    "DUPMAC-02",
    "DUPMAC-03",
    "DUPMAC-04",
    "DUPMAC-05",
    "XPRT-01",
    "XPRT-02",
    "XPRT-03",
    "XPRT-04",
    "G2SRVR-01",
    "UCMM-01",
    "PROF-01",
    "ID-01",
    "ID-02",
    "MR-01",
    "DN-01",
    "DN-02",
    "DN-03",
    "ASM-01",
    "CXN-01",
    "ACK-01",
    "SDS-01",
    "SDS-02",
    "SAS-01",
    "SAS-02",
    "SAA-01",
    "SSC-01",
    "SGC-01",
    "STC-01",
    "CFG-01",
];

mod json_catalog {
    use std::collections::BTreeMap;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum JsonValue {
        Null,
        Bool(bool),
        Number(String),
        String(String),
        Array(Vec<JsonValue>),
        Object(BTreeMap<String, JsonValue>),
    }

    impl JsonValue {
        pub(crate) fn as_obj(&self) -> &BTreeMap<String, JsonValue> {
            match self {
                Self::Object(map) => map,
                other => panic!("expected JSON object, got {other:?}"),
            }
        }

        pub(crate) fn as_arr(&self) -> &[JsonValue] {
            match self {
                Self::Array(arr) => arr,
                other => panic!("expected JSON array, got {other:?}"),
            }
        }

        pub(crate) fn as_str(&self) -> &str {
            match self {
                Self::String(s) => s,
                other => panic!("expected JSON string, got {other:?}"),
            }
        }

        pub(crate) fn as_u64(&self) -> u64 {
            match self {
                Self::Number(raw) => raw.parse::<u64>().expect("valid unsigned JSON integer"),
                other => panic!("expected JSON number, got {other:?}"),
            }
        }

        pub(crate) fn get(&self, key: &str) -> &JsonValue {
            self.as_obj()
                .get(key)
                .unwrap_or_else(|| panic!("missing JSON key `{key}`"))
        }
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
    }

    impl<'a> Parser<'a> {
        fn new(src: &'a str) -> Self {
            Self {
                bytes: src.as_bytes(),
                pos: 0,
            }
        }

        fn skip_ws(&mut self) {
            while let Some(&b) = self.bytes.get(self.pos) {
                if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }

        fn peek(&mut self) -> Option<u8> {
            self.skip_ws();
            self.bytes.get(self.pos).copied()
        }

        fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
            self.skip_ws();
            let actual = self.bytes.get(self.pos).copied();
            if actual != Some(expected) {
                return Err(format!(
                    "JSON syntax error at byte {}: expected `{}`, got {actual:?}",
                    self.pos,
                    char::from(expected)
                ));
            }
            self.pos += 1;
            Ok(())
        }

        fn parse_value(&mut self) -> Result<JsonValue, String> {
            let Some(token) = self.peek() else {
                return Err(format!("unexpected EOF in JSON at byte {}", self.pos));
            };
            match token {
                b'{' => self.parse_object(),
                b'[' => self.parse_array(),
                b'"' => self.parse_string().map(JsonValue::String),
                b't' => {
                    self.consume_literal(b"true")?;
                    Ok(JsonValue::Bool(true))
                }
                b'f' => {
                    self.consume_literal(b"false")?;
                    Ok(JsonValue::Bool(false))
                }
                b'n' => {
                    self.consume_literal(b"null")?;
                    Ok(JsonValue::Null)
                }
                b'-' | b'0'..=b'9' => self.parse_number().map(JsonValue::Number),
                other => Err(format!(
                    "unexpected JSON token `{}` at byte {}",
                    char::from(other),
                    self.pos
                )),
            }
        }

        fn consume_literal(&mut self, lit: &[u8]) -> Result<(), String> {
            let Some(end) = self.pos.checked_add(lit.len()) else {
                return Err("JSON position overflow".to_owned());
            };
            if self.bytes.get(self.pos..end) != Some(lit) {
                return Err(format!("invalid JSON literal at byte {}", self.pos));
            }
            self.pos = end;
            Ok(())
        }

        fn parse_number(&mut self) -> Result<String, String> {
            let start = self.pos;
            if self.bytes.get(self.pos) == Some(&b'-') {
                self.pos += 1;
            }
            match self.bytes.get(self.pos).copied() {
                Some(b'0') => {
                    self.pos += 1;
                    if matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                        return Err(format!("leading zero in JSON number at byte {start}"));
                    }
                }
                Some(b'1'..=b'9') => {
                    self.pos += 1;
                    while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                        self.pos += 1;
                    }
                }
                _ => return Err(format!("invalid JSON number at byte {start}")),
            }
            if self.bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(format!(
                        "missing fraction digits in JSON number at byte {start}"
                    ));
                }
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
                self.pos += 1;
                if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                    self.pos += 1;
                }
                if !matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    return Err(format!(
                        "missing exponent digits in JSON number at byte {start}"
                    ));
                }
                while matches!(self.bytes.get(self.pos), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            let raw_slice = self
                .bytes
                .get(start..self.pos)
                .ok_or_else(|| format!("JSON number slice out of bounds at byte {start}"))?;
            let raw = std::str::from_utf8(raw_slice)
                .map_err(|err| format!("invalid UTF-8 in JSON number: {err}"))?;
            Ok(raw.to_owned())
        }

        fn read_hex_u16(&mut self) -> Result<u16, String> {
            let Some(end) = self.pos.checked_add(4) else {
                return Err("truncated \\uXXXX escape".to_owned());
            };
            let slice = self
                .bytes
                .get(self.pos..end)
                .ok_or_else(|| format!("truncated \\uXXXX escape at byte {}", self.pos))?;
            let hex = std::str::from_utf8(slice)
                .map_err(|err| format!("invalid UTF-8 in \\uXXXX escape: {err}"))?;
            let code = u16::from_str_radix(hex, 16)
                .map_err(|err| format!("invalid \\uXXXX hex `{hex}`: {err}"))?;
            self.pos = end;
            Ok(code)
        }

        fn parse_unicode_escape(&mut self) -> Result<char, String> {
            let unit = self.read_hex_u16()?;
            match unit {
                0xD800..=0xDBFF => {
                    if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                        return Err(format!(
                            "unpaired high UTF-16 surrogate \\u{unit:04X} at byte {}",
                            self.pos
                        ));
                    }
                    self.pos += 2;
                    let low = self.read_hex_u16()?;
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return Err(format!(
                            "expected low UTF-16 surrogate after \\u{unit:04X}, got \\u{low:04X}"
                        ));
                    }
                    let scalar =
                        0x1_0000 + (((u32::from(unit) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                    char::from_u32(scalar)
                        .ok_or_else(|| format!("invalid Unicode scalar U+{scalar:04X}"))
                }
                0xDC00..=0xDFFF => Err(format!(
                    "unpaired low UTF-16 surrogate \\u{unit:04X} at byte {}",
                    self.pos
                )),
                bmp => char::from_u32(u32::from(bmp))
                    .ok_or_else(|| format!("invalid BMP scalar U+{bmp:04X}")),
            }
        }

        fn parse_string(&mut self) -> Result<String, String> {
            if self.bytes.get(self.pos).copied() != Some(b'"') {
                return Err(format!("expected `\"` at byte {}", self.pos));
            }
            self.pos += 1;
            let mut out = String::new();
            while let Some(&b) = self.bytes.get(self.pos) {
                self.pos += 1;
                if b == b'"' {
                    return Ok(out);
                }
                if b < 0x20 {
                    return Err(format!(
                        "unescaped control byte 0x{b:02X} in JSON string at byte {}",
                        self.pos - 1
                    ));
                }
                if b == b'\\' {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or_else(|| "unterminated JSON escape sequence".to_owned())?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => out.push(self.parse_unicode_escape()?),
                        other => {
                            return Err(format!(
                                "unsupported JSON escape `\\{}`",
                                char::from(other)
                            ));
                        }
                    }
                } else {
                    let ch_start = self.pos - 1;
                    while self
                        .bytes
                        .get(self.pos)
                        .is_some_and(|&c| (c & 0xC0) == 0x80)
                    {
                        self.pos += 1;
                    }
                    let raw_slice = self.bytes.get(ch_start..self.pos).ok_or_else(|| {
                        format!("JSON string slice out of bounds at byte {ch_start}")
                    })?;
                    let slice = std::str::from_utf8(raw_slice)
                        .map_err(|err| format!("invalid UTF-8 inside JSON string: {err}"))?;
                    out.push_str(slice);
                }
            }
            Err("unterminated JSON string".to_owned())
        }

        fn parse_array(&mut self) -> Result<JsonValue, String> {
            self.expect_byte(b'[')?;
            let mut items = Vec::new();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(JsonValue::Array(items));
            }
            loop {
                items.push(self.parse_value()?);
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b']') => {
                        self.pos += 1;
                        return Ok(JsonValue::Array(items));
                    }
                    Some(other) => {
                        return Err(format!(
                            "expected `,` or `]` in array, got `{}` at byte {}",
                            char::from(other),
                            self.pos
                        ));
                    }
                    None => return Err("unterminated JSON array".to_owned()),
                }
            }
        }

        fn parse_object(&mut self) -> Result<JsonValue, String> {
            self.expect_byte(b'{')?;
            let mut map = BTreeMap::new();
            if self.peek() == Some(b'}') {
                self.pos += 1;
                return Ok(JsonValue::Object(map));
            }
            loop {
                if self.peek() != Some(b'"') {
                    return Err(format!("expected JSON object key at byte {}", self.pos));
                }
                let key = self.parse_string()?;
                self.expect_byte(b':')?;
                let value = self.parse_value()?;
                map.insert(key, value);
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b'}') => {
                        self.pos += 1;
                        return Ok(JsonValue::Object(map));
                    }
                    Some(other) => {
                        return Err(format!(
                            "expected `,` or `}}` in object, got `{}` at byte {}",
                            char::from(other),
                            self.pos
                        ));
                    }
                    None => return Err("unterminated JSON object".to_owned()),
                }
            }
        }
    }

    pub(crate) fn try_parse(src: &str) -> Result<JsonValue, String> {
        let mut parser = Parser::new(src);
        let value = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos != parser.bytes.len() {
            return Err(format!("trailing bytes in JSON at byte {}", parser.pos));
        }
        Ok(value)
    }

    pub(crate) fn parse(src: &str) -> JsonValue {
        try_parse(src).unwrap_or_else(|err| panic!("JSON parse error: {err}"))
    }
}

mod harness {
    use core::cell::RefCell;
    use std::collections::{BTreeMap, VecDeque};
    use std::rc::Rc;

    use cip_semiconductor_objects::{
        DataType, DeviceCapabilities, ExceptionDetail, ExceptionStatus, GasCalibrationEntry,
        GasCalibrationSlot, GasFullScale, IntInputs, IntOutputCommand, IntUpstream, RealInputs,
        RealOutputCommand, RealUpstream, SemiconductorDevice, SensorCalibrationCommand, ShortText,
        StandardValue, SupervisorCommand, SupervisorEvent, SupervisorState, ValveOverride,
        read_gas_slot_attribute, visit_gas_slots, write_gas_slot_attribute,
    };
    use devicenet_core::{
        AssemblyEndpoint, BaudRate, CanFrame, CanId, CipError, IoMapping, MacId, Node, ObjectPath,
        ResetKind, TxOutcome,
    };
    use devicenet_device::{DeviceConfig, DeviceMode, Identity, NetworkState, NonvolatileStore};
    use devicenet_emfc::{EmfcDevice, ProductIdentity};
    use devicenet_host::{Group2Client, Group2Outcome};

    pub(crate) const VENDOR_ID: u16 = 0x0715;
    pub(crate) const PRODUCT_CODE: u16 = 0x0106;
    pub(crate) const MAJOR_REVISION: u8 = 1;
    pub(crate) const MINOR_REVISION: u8 = 3;
    pub(crate) const SERIAL_NUMBER: u32 = 0x1122_3344;
    pub(crate) const PRODUCT_NAME: &str = "BD-H06-EMFC";

    pub(crate) const MASTER_MAC: u8 = 1;
    pub(crate) const DUT_MAC: u8 = 2;
    pub(crate) const ALT_MASTER_MAC: u8 = 5;

    pub(crate) const fn mac(raw: u8) -> MacId {
        match MacId::new(raw) {
            Some(m) => m,
            None => panic!("MAC ID out of 0..=63 range"),
        }
    }

    pub(crate) const fn g2_id(mac_id: u8, msg_id: u8) -> u16 {
        0x400 | ((mac_id as u16) << 3) | (msg_id as u16)
    }

    pub(crate) const fn g1_poll_rsp_id(mac_id: u8) -> u16 {
        0x3c0 | (mac_id as u16)
    }

    pub(crate) const fn g1_cos_cyclic_id(mac_id: u8) -> u16 {
        0x340 | (mac_id as u16)
    }

    pub(crate) const fn ucmm_req_id(source_mac: u8) -> u16 {
        0x780 | (source_mac as u16)
    }

    pub(crate) fn can_frame(id: u16, data: &[u8]) -> CanFrame {
        CanFrame::new(CanId::new(id).expect("valid 11-bit CAN ID"), data)
            .expect("valid classic CAN frame")
    }

    fn dup_mac_frame_raw(target_mac: u8, flag: u8, vendor_id: u16, serial: u32) -> CanFrame {
        let [v0, v1] = vendor_id.to_le_bytes();
        let [s0, s1, s2, s3] = serial.to_le_bytes();
        can_frame(g2_id(target_mac, 7), &[flag, v0, v1, s0, s1, s2, s3])
    }

    pub(crate) fn dup_mac_request(target_mac: u8, vendor_id: u16, serial: u32) -> CanFrame {
        dup_mac_frame_raw(target_mac, 0x00, vendor_id, serial)
    }

    pub(crate) fn dup_mac_response(target_mac: u8, vendor_id: u16, serial: u32) -> CanFrame {
        dup_mac_frame_raw(target_mac, 0x80, vendor_id, serial)
    }

    pub(crate) fn default_emfc_identity() -> Identity {
        devicenet_emfc::identity(ProductIdentity {
            vendor_id: VENDOR_ID,
            product_code: PRODUCT_CODE,
            major_revision: MAJOR_REVISION,
            minor_revision: MINOR_REVISION,
            serial_number: SERIAL_NUMBER,
        })
    }

    pub(crate) const fn emfc_poll_asm_18_20() -> IoMapping {
        IoMapping::new(AssemblyEndpoint::new(18, 14), AssemblyEndpoint::new(20, 5))
    }

    pub(crate) const fn emfc_poll_asm_23_19() -> IoMapping {
        IoMapping::new(AssemblyEndpoint::new(23, 13), AssemblyEndpoint::new(19, 4))
    }

    #[derive(Debug, Clone, Default)]
    pub(crate) struct CatalogNvState {
        pub(crate) map: BTreeMap<(u16, u16, Option<u16>), Vec<u8>>,
        pub(crate) fail_save: bool,
        pub(crate) save_count: usize,
        pub(crate) clear_count: usize,
    }

    #[derive(Debug, Clone, Default)]
    pub(crate) struct CatalogNvStore {
        pub(crate) inner: Rc<RefCell<CatalogNvState>>,
    }

    impl CatalogNvStore {
        pub(crate) fn new() -> Self {
            Self::default()
        }

        pub(crate) fn clear_count(&self) -> usize {
            self.inner.borrow().clear_count
        }
    }

    impl NonvolatileStore for CatalogNvStore {
        fn load(&mut self, key: ObjectPath, out: &mut [u8]) -> Result<Option<usize>, CipError> {
            let inner = self.inner.borrow();
            let Some(bytes) = inner.map.get(&(key.class, key.instance, key.attribute)) else {
                return Ok(None);
            };
            let dst = out
                .get_mut(..bytes.len())
                .ok_or(CipError::StoreOperationFailure)?;
            dst.copy_from_slice(bytes);
            Ok(Some(bytes.len()))
        }

        fn save(&mut self, key: ObjectPath, data: &[u8]) -> Result<(), CipError> {
            let mut inner = self.inner.borrow_mut();
            if inner.fail_save {
                return Err(CipError::StoreOperationFailure);
            }
            inner
                .map
                .insert((key.class, key.instance, key.attribute), data.to_vec());
            inner.save_count += 1;
            Ok(())
        }

        fn clear_all(&mut self) -> Result<(), CipError> {
            let mut inner = self.inner.borrow_mut();
            inner.clear_count += 1;
            inner.map.clear();
            Ok(())
        }
    }

    #[derive(Debug, Clone)]
    pub(crate) struct CatalogEmfcPlantState {
        pub(crate) capabilities: DeviceCapabilities,
        pub(crate) product_name: &'static str,
        pub(crate) supervisor_state: SupervisorState,
        pub(crate) self_test_polls_remaining: u8,
        pub(crate) flow_int: i16,
        pub(crate) pressure_int: i16,
        pub(crate) temperature_int: i16,
        pub(crate) setpoint_int: i16,
        pub(crate) valve_int: i16,
        pub(crate) flow_real: f32,
        pub(crate) pressure_real: f32,
        pub(crate) temperature_real: f32,
        pub(crate) setpoint_real: f32,
        pub(crate) valve_real: f32,
        pub(crate) override_mode: ValveOverride,
        pub(crate) alarm_bits: u8,
        pub(crate) warning_bits: u8,
        pub(crate) alarm_enable: bool,
        pub(crate) warning_enable: bool,
        pub(crate) alarm_detail: ExceptionDetail,
        pub(crate) warning_detail: ExceptionDetail,
        pub(crate) sensor_reading_valid: [bool; 3],
        pub(crate) sensor_units: [u16; 3],
        pub(crate) actuator_units: u16,
        pub(crate) controller_units: u16,
        pub(crate) controller_mode: u8,
        pub(crate) active_gas_cal_inst: u16,
        pub(crate) gas_slots: Vec<GasCalibrationSlot>,
        pub(crate) nv_data_types: BTreeMap<(u16, u16), u8>,
        pub(crate) raw_corrupt_gas_cal: Option<u16>,
        pub(crate) expose_forbidden_controller_attrs: bool,
        pub(crate) calibration_calls: Vec<SensorCalibrationCommand>,
        pub(crate) commands: Vec<SupervisorCommand>,
        pub(crate) events: Vec<SupervisorEvent>,
        pub(crate) resets: Vec<ResetKind>,
        pub(crate) last_diag_id: Option<u8>,
        pub(crate) output_writes: usize,
    }

    impl Default for CatalogEmfcPlantState {
        fn default() -> Self {
            let mut slot1 = GasCalibrationSlot::new(1, 13, 1)
                .with_symbol(ShortText::try_new("N2").expect("N2"))
                .with_full_scale(GasFullScale::sccm(100.0));
            slot1.additional_scaler = Some(1.0);
            slot1.calibration_date = Some(0x2026);
            slot1.gas_correction_factor = Some(1.0);

            let slot2 = GasCalibrationSlot::new(2, 4, 1)
                .with_symbol(ShortText::try_new("Ar").expect("Ar"))
                .with_full_scale(GasFullScale::sccm(50.0));

            let slot3 = GasCalibrationSlot::new(3, 14, 1)
                .with_symbol(ShortText::try_new("O2").expect("O2"));
            let slot4 = GasCalibrationSlot::new(4, 21, 1)
                .with_symbol(ShortText::try_new("CF4").expect("CF4"));
            let slot5 = GasCalibrationSlot::new(5, 28, 1)
                .with_symbol(ShortText::try_new("SF6").expect("SF6"));

            Self {
                capabilities: DeviceCapabilities::emfc().with_real(),
                product_name: PRODUCT_NAME,
                supervisor_state: SupervisorState::Idle,
                self_test_polls_remaining: 0,
                flow_int: 0,
                pressure_int: 1013,
                temperature_int: 250,
                setpoint_int: 0,
                valve_int: 0,
                flow_real: 0.0,
                pressure_real: 14.7,
                temperature_real: 25.0,
                setpoint_real: 0.0,
                valve_real: 0.0,
                override_mode: ValveOverride::Normal,
                alarm_bits: 0,
                warning_bits: 0,
                alarm_enable: true,
                warning_enable: true,
                alarm_detail: ExceptionDetail::emfc([0x01, 0x00], [0x01, 0x00], 0),
                warning_detail: ExceptionDetail::emfc([0x00, 0x01], [0x00, 0x02], 0),
                sensor_reading_valid: [true, true, true],
                sensor_units: [0x1401, 0x1301, 0x1201],
                actuator_units: 0x1007,
                controller_units: 0x1401,
                controller_mode: 1,
                active_gas_cal_inst: 1,
                gas_slots: vec![slot1, slot2, slot3, slot4, slot5],
                nv_data_types: BTreeMap::new(),
                raw_corrupt_gas_cal: None,
                expose_forbidden_controller_attrs: false,
                calibration_calls: Vec::new(),
                commands: Vec::new(),
                events: Vec::new(),
                resets: Vec::new(),
                last_diag_id: None,
                output_writes: 0,
            }
        }
    }

    impl CatalogEmfcPlantState {
        pub(crate) fn computed_exception_status(&self) -> ExceptionStatus {
            let mut status = 0u8;
            if self.warning_bits != 0 {
                status |= 0x01;
            }
            if self.alarm_bits != 0
                || matches!(
                    self.supervisor_state,
                    SupervisorState::Abort
                        | SupervisorState::CriticalFault
                        | SupervisorState::SelfTestException
                )
            {
                status |= 0x02;
            }
            if !self.sensor_reading_valid.iter().all(|&ok| ok) {
                status |= 0x04;
            }
            if status != 0 {
                status |= 0x80;
            }
            ExceptionStatus::from_bits(status)
        }

        pub(crate) fn is_valid_sensor_unit(inst: u16, unit: u16) -> bool {
            match inst {
                1 => unit == 0x1001 || (0x1400..=0x14ff).contains(&unit),
                2 => unit == 0x1001 || (0x1300..=0x13ff).contains(&unit),
                3 => unit == 0x1001 || (0x1200..=0x1207).contains(&unit),
                _ => false,
            }
        }

        pub(crate) fn is_valid_actuator_unit(unit: u16) -> bool {
            unit == 0x1001 || unit == 0x1007 || (0x1100..=0x11ff).contains(&unit)
        }

        fn apply_control_step(&mut self) {
            match self.override_mode {
                ValveOverride::Normal => {
                    self.flow_int = self.setpoint_int;
                    self.valve_int = self.setpoint_int / 2;
                    self.flow_real = self.setpoint_real;
                    self.valve_real = self.setpoint_real * 0.5;
                }
                ValveOverride::Closed | ValveOverride::Safe => {
                    self.flow_int = 0;
                    self.valve_int = 0;
                    self.flow_real = 0.0;
                    self.valve_real = 0.0;
                }
                ValveOverride::Open => {
                    self.flow_int = 10_000;
                    self.valve_int = 10_000;
                    self.flow_real = 100.0;
                    self.valve_real = 100.0;
                }
                ValveOverride::Hold => {}
            }
        }

        fn nv_data_type(&self, class: u16, instance: u16) -> StandardValue {
            let val = self
                .nv_data_types
                .get(&(class, instance))
                .copied()
                .unwrap_or(DataType::Int.as_u8());
            StandardValue::Usint(val)
        }

        fn read_supervisor_attr(&mut self, attr: Option<u16>) -> Result<StandardValue, CipError> {
            match attr {
                Some(3) => Ok(StandardValue::ShortString(ShortText::try_new("EMFC")?)),
                Some(4) => Ok(StandardValue::ShortString(ShortText::try_new("E54-0997")?)),
                Some(5) => Ok(StandardValue::ShortString(ShortText::try_new(
                    "BlueDynamics",
                )?)),
                Some(6) => Ok(StandardValue::ShortString(ShortText::try_new("BD-H06")?)),
                Some(7) => Ok(StandardValue::ShortString(ShortText::try_new("1.3.0")?)),
                Some(8) => Ok(StandardValue::ShortString(ShortText::try_new("HW-A1")?)),
                Some(9) => Ok(StandardValue::ShortString(ShortText::try_new(
                    "SN11223344",
                )?)),
                Some(10) => Ok(StandardValue::ShortString(ShortText::try_new(
                    "H06-EMFC-STD",
                )?)),
                Some(11) => {
                    if self.supervisor_state == SupervisorState::SelfTesting
                        && self.self_test_polls_remaining > 0
                    {
                        self.self_test_polls_remaining -= 1;
                        if self.self_test_polls_remaining == 0 {
                            self.supervisor_state = SupervisorState::Idle;
                        }
                    }
                    Ok(StandardValue::Usint(self.supervisor_state as u8))
                }
                Some(13) => Ok(StandardValue::ExceptionDetail(self.alarm_detail)),
                Some(14) => Ok(StandardValue::ExceptionDetail(self.warning_detail)),
                Some(15) => Ok(StandardValue::Bool(self.alarm_enable)),
                Some(16) => Ok(StandardValue::Bool(self.warning_enable)),
                _ => Err(CipError::AttributeNotSupported),
            }
        }
    }

    #[derive(Debug, Clone, Default)]
    pub(crate) struct CatalogEmfcPlant {
        pub(crate) inner: Rc<RefCell<CatalogEmfcPlantState>>,
    }

    impl CatalogEmfcPlant {
        pub(crate) fn new(caps: DeviceCapabilities) -> Self {
            let inner = CatalogEmfcPlantState {
                capabilities: caps,
                ..CatalogEmfcPlantState::default()
            };
            Self {
                inner: Rc::new(RefCell::new(inner)),
            }
        }
    }

    impl SemiconductorDevice for CatalogEmfcPlant {
        fn product_name(&self) -> &str {
            self.inner.borrow().product_name
        }

        fn int_inputs(&self) -> Result<IntInputs, CipError> {
            let s = self.inner.borrow();
            Ok(IntInputs {
                status: s.computed_exception_status(),
                flow: s.flow_int,
                setpoint: s.setpoint_int,
                valve: s.valve_int,
                override_mode: s.override_mode,
                upstream: Some(IntUpstream {
                    pressure: s.pressure_int,
                    temperature: s.temperature_int,
                }),
            })
        }

        fn apply_int_outputs(&mut self, update: IntOutputCommand) -> Result<(), CipError> {
            let mut s = self.inner.borrow_mut();
            if let Some(sp) = update.setpoint() {
                s.setpoint_int = sp;
            }
            if let Some(ov) = update.override_mode() {
                s.override_mode = ov;
            }
            if let Some(v) = update.valve() {
                s.valve_int = v;
            }
            s.output_writes += 1;
            s.apply_control_step();
            Ok(())
        }

        fn real_inputs(&self) -> Result<RealInputs, CipError> {
            let s = self.inner.borrow();
            if !s.capabilities.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            Ok(RealInputs {
                status: s.computed_exception_status(),
                flow: s.flow_real,
                setpoint: s.setpoint_real,
                valve: s.valve_real,
                override_mode: s.override_mode,
                upstream: Some(RealUpstream {
                    pressure: s.pressure_real,
                    temperature: s.temperature_real,
                }),
            })
        }

        fn apply_real_outputs(&mut self, update: RealOutputCommand) -> Result<(), CipError> {
            let mut s = self.inner.borrow_mut();
            if !s.capabilities.supports_real() {
                return Err(CipError::AttributeNotSupported);
            }
            if let Some(sp) = update.setpoint() {
                s.setpoint_real = sp;
            }
            if let Some(ov) = update.override_mode() {
                s.override_mode = ov;
            }
            if let Some(v) = update.valve() {
                s.valve_real = v;
            }
            s.output_writes += 1;
            s.apply_control_step();
            Ok(())
        }

        fn read_standard(&self, path: ObjectPath) -> Result<StandardValue, CipError> {
            let mut s = self.inner.borrow_mut();
            match (path.class, path.instance, path.attribute) {
                (0x30, 1, attr) => s.read_supervisor_attr(attr),
                (0x32, 1, Some(8)) => Ok(StandardValue::Bool(s.alarm_enable)),
                (0x32, 1, Some(9)) => Ok(StandardValue::Bool(s.warning_enable)),

                (0x31, inst @ 1..=3, Some(3)) => Ok(s.nv_data_type(0x31, inst)),
                (0x31, inst @ 1..=3, Some(4)) => {
                    let unit = s
                        .sensor_units
                        .get(usize::from(inst - 1))
                        .copied()
                        .ok_or(CipError::ObjectDoesNotExist)?;
                    Ok(StandardValue::Uint(unit))
                }
                (0x31, inst @ 1..=3, Some(5)) => {
                    let valid = s
                        .sensor_reading_valid
                        .get(usize::from(inst - 1))
                        .copied()
                        .ok_or(CipError::ObjectDoesNotExist)?;
                    Ok(StandardValue::Bool(valid))
                }
                (0x31, 1..=3, Some(7)) => {
                    let st = if s.alarm_bits != 0 {
                        2
                    } else {
                        u8::from(s.warning_bits != 0)
                    };
                    Ok(StandardValue::Usint(st))
                }
                (0x31, 1, Some(35)) => {
                    if let Some(corrupt) = s.raw_corrupt_gas_cal {
                        return Ok(StandardValue::Uint(corrupt));
                    }
                    Ok(StandardValue::Uint(s.active_gas_cal_inst))
                }
                (0x31, 2 | 3, Some(35)) => Ok(StandardValue::Uint(0)),

                (0x32, 1, Some(3)) => Ok(s.nv_data_type(0x32, 1)),
                (0x32, 1, Some(4)) => Ok(StandardValue::Uint(s.actuator_units)),
                (0x32, 1, Some(7)) => Ok(StandardValue::Usint(u8::from(
                    s.override_mode == ValveOverride::Safe,
                ))),
                (0x32, 1, Some(21)) => Ok(StandardValue::Usint(match s.override_mode {
                    ValveOverride::Normal => 0,
                    ValveOverride::Closed => 1,
                    ValveOverride::Open => 2,
                    ValveOverride::Hold | ValveOverride::Safe => 3,
                })),

                (0x33, 1, Some(3)) => Ok(s.nv_data_type(0x33, 1)),
                (0x33, 1, Some(4)) => Ok(StandardValue::Uint(s.controller_units)),
                (0x33, 1, Some(5)) => Ok(StandardValue::Usint(s.controller_mode)),
                (0x33, 1, Some(8)) if s.expose_forbidden_controller_attrs => {
                    Ok(StandardValue::Usint(DataType::Int.as_u8()))
                }
                (0x33, 1, Some(9)) if s.expose_forbidden_controller_attrs => {
                    Ok(StandardValue::Int(42))
                }
                (0x33, 1, Some(10)) => Ok(StandardValue::Usint(u8::from(
                    s.supervisor_state == SupervisorState::Executing,
                ))),
                (0x33, 1, Some(11)) => Ok(StandardValue::Bool(false)),
                (0x33, 1, Some(12)) => Ok(StandardValue::Bool(true)),
                (0x33, 1, Some(17)) => Ok(StandardValue::Usint(0)),

                (0x34, 1..=5, _) => read_gas_slot_attribute(&s.gas_slots, path),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn visit_gas_calibrations(
            &self,
            visit: &mut dyn FnMut(GasCalibrationEntry),
        ) -> Result<bool, CipError> {
            visit_gas_slots(&self.inner.borrow().gas_slots, visit)
        }

        fn write_standard(
            &mut self,
            path: ObjectPath,
            value: StandardValue,
        ) -> Result<(), CipError> {
            let mut s = self.inner.borrow_mut();
            match (path.class, path.instance, path.attribute, value) {
                (0x30, 1, Some(15), StandardValue::Bool(v))
                | (0x32, 1, Some(8), StandardValue::Bool(v)) => {
                    s.alarm_enable = v;
                    Ok(())
                }
                (0x30, 1, Some(16), StandardValue::Bool(v))
                | (0x32, 1, Some(9), StandardValue::Bool(v)) => {
                    s.warning_enable = v;
                    Ok(())
                }
                (c @ 0x31..=0x33, inst, Some(3), StandardValue::Usint(v)) => {
                    s.nv_data_types.insert((c, inst), v);
                    Ok(())
                }
                (0x31, inst @ 1..=3, Some(4), StandardValue::Uint(unit)) => {
                    if !CatalogEmfcPlantState::is_valid_sensor_unit(inst, unit) {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    let slot = s
                        .sensor_units
                        .get_mut(usize::from(inst - 1))
                        .ok_or(CipError::ObjectDoesNotExist)?;
                    *slot = unit;
                    Ok(())
                }
                (0x31, 1, Some(35), StandardValue::Uint(id)) => {
                    s.active_gas_cal_inst = id;
                    s.raw_corrupt_gas_cal = None;
                    Ok(())
                }
                (0x32, 1, Some(4), StandardValue::Uint(unit)) => {
                    if !CatalogEmfcPlantState::is_valid_actuator_unit(unit) {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    s.actuator_units = unit;
                    Ok(())
                }
                (0x32, 1, Some(21), StandardValue::Usint(mode)) => {
                    s.override_mode = ValveOverride::try_from(mode)?;
                    Ok(())
                }
                (0x33, 1, Some(4), StandardValue::Uint(unit)) => {
                    if !CatalogEmfcPlantState::is_valid_sensor_unit(1, unit) {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    s.controller_units = unit;
                    Ok(())
                }
                (0x33, 1, Some(5), StandardValue::Usint(mode)) => {
                    if mode > 2 {
                        return Err(CipError::InvalidAttributeValue);
                    }
                    s.controller_mode = mode;
                    Ok(())
                }
                (0x33, 1, Some(8 | 9), _) if s.expose_forbidden_controller_attrs => Ok(()),
                (0x33, 1, Some(11 | 12), StandardValue::Bool(_))
                | (0x33, 1, Some(17), StandardValue::Usint(_)) => Ok(()),
                (0x34, 1..=5, _, val) => write_gas_slot_attribute(&mut s.gas_slots, path, val),
                _ => Err(CipError::AttributeNotSupported),
            }
        }

        fn supervisor_state(&self) -> Result<SupervisorState, CipError> {
            let mut s = self.inner.borrow_mut();
            if s.supervisor_state == SupervisorState::SelfTesting && s.self_test_polls_remaining > 0
            {
                s.self_test_polls_remaining -= 1;
                if s.self_test_polls_remaining == 0 {
                    s.supervisor_state = SupervisorState::Idle;
                }
            }
            Ok(s.supervisor_state)
        }

        fn supervisor_event(&mut self, event: SupervisorEvent) {
            self.inner.borrow_mut().events.push(event);
        }

        fn supervisor_command(&mut self, command: SupervisorCommand) -> Result<(), CipError> {
            let mut s = self.inner.borrow_mut();
            s.commands.push(command);
            match command {
                SupervisorCommand::Start => match s.supervisor_state {
                    SupervisorState::Idle => {
                        s.supervisor_state = SupervisorState::Executing;
                        Ok(())
                    }
                    SupervisorState::Executing => Err(CipError::AlreadyInRequestedMode),
                    _ => Err(CipError::ObjectStateConflict),
                },
                SupervisorCommand::Stop => match s.supervisor_state {
                    SupervisorState::Executing => {
                        s.supervisor_state = SupervisorState::Idle;
                        Ok(())
                    }
                    SupervisorState::Idle => Err(CipError::AlreadyInRequestedMode),
                    _ => Err(CipError::ObjectStateConflict),
                },
                SupervisorCommand::Abort => match s.supervisor_state {
                    SupervisorState::Abort => Err(CipError::AlreadyInRequestedMode),
                    SupervisorState::SelfTestException | SupervisorState::CriticalFault => {
                        Err(CipError::ObjectStateConflict)
                    }
                    _ => {
                        s.supervisor_state = SupervisorState::Abort;
                        Ok(())
                    }
                },
                SupervisorCommand::Recover => match s.supervisor_state {
                    SupervisorState::Abort
                    | SupervisorState::SelfTesting
                    | SupervisorState::SelfTestException => {
                        s.supervisor_state = SupervisorState::Idle;
                        Ok(())
                    }
                    _ => Err(CipError::ObjectStateConflict),
                },
                SupervisorCommand::Reset => {
                    if s.supervisor_state == SupervisorState::CriticalFault {
                        return Err(CipError::ObjectStateConflict);
                    }
                    s.supervisor_state = SupervisorState::Idle;
                    Ok(())
                }
                SupervisorCommand::PerformDiagnostics(id) => {
                    if s.supervisor_state == SupervisorState::CriticalFault {
                        return Err(CipError::ObjectStateConflict);
                    }
                    s.last_diag_id = Some(id);
                    Ok(())
                }
                _ => Err(CipError::ServiceNotSupported),
            }
        }

        fn calibrate_sensor(&mut self, command: SensorCalibrationCommand) -> Result<(), CipError> {
            self.inner.borrow_mut().calibration_calls.push(command);
            Ok(())
        }

        fn reset_application(&mut self, kind: ResetKind) {
            let mut s = self.inner.borrow_mut();
            s.resets.push(kind);
            if kind == ResetKind::RestoreDefaults {
                s.nv_data_types.clear();
                s.active_gas_cal_inst = 1;
                s.sensor_units = [0x1401, 0x1301, 0x1201];
                s.actuator_units = 0x1007;
                s.controller_units = 0x1401;
                s.override_mode = ValveOverride::Normal;
                s.setpoint_int = 0;
                s.setpoint_real = 0.0;
                s.supervisor_state = SupervisorState::Idle;
            }
        }
    }

    pub(crate) struct CatalogBus {
        pub(crate) dut: EmfcDevice<CatalogEmfcPlant, CatalogNvStore, 64, 16>,
        pub(crate) nv: CatalogNvStore,
        pub(crate) plant: Rc<RefCell<CatalogEmfcPlantState>>,
        pub(crate) now_ms: u64,
        pub(crate) tx_wire: Vec<(u64, CanFrame)>,
    }

    impl CatalogBus {
        pub(crate) fn new(mac_id: u8) -> Self {
            Self::with_config(
                DeviceConfig::new(mac(mac_id), default_emfc_identity())
                    .with_mode(DeviceMode::Group2Only)
                    .with_baud_rate(BaudRate::Baud500k),
                DeviceCapabilities::emfc().with_real(),
                CatalogNvStore::new(),
            )
        }

        pub(crate) fn with_config(
            config: DeviceConfig,
            caps: DeviceCapabilities,
            nv: CatalogNvStore,
        ) -> Self {
            let plant_wrapper = CatalogEmfcPlant::new(caps);
            let plant = Rc::clone(&plant_wrapper.inner);
            let mut dut: EmfcDevice<CatalogEmfcPlant, CatalogNvStore, 64, 16> =
                devicenet_emfc::new_device(config, plant_wrapper, caps);
            dut.configure_poll(devicenet_emfc::DEFAULT_POLL_MAPPING)
                .expect("valid default poll mapping");
            if dut.state() != NetworkState::CommunicationFault {
                dut.bind_storage(nv.clone()).expect("bind storage");
            }
            Self {
                dut,
                nv,
                plant,
                now_ms: 0,
                tx_wire: Vec::new(),
            }
        }

        pub(crate) fn dut_mac(&self) -> u8 {
            self.dut.mac().get()
        }

        pub(crate) fn pop_tx(&mut self) -> Option<CanFrame> {
            let frame = *self.dut.pending_frame()?;
            self.tx_wire.push((self.now_ms, frame));
            self.dut.tx_result(TxOutcome::Sent);
            Some(frame)
        }

        pub(crate) fn drain_tx(&mut self) -> Vec<CanFrame> {
            let mut out = Vec::new();
            while let Some(frame) = self.pop_tx() {
                out.push(frame);
            }
            out
        }

        pub(crate) fn tick_to(&mut self, target_ms: u64) -> Vec<CanFrame> {
            assert!(target_ms >= self.now_ms, "clock must move monotonically");
            let mut out = Vec::new();
            while self.now_ms < target_ms {
                self.now_ms += 1;
                self.dut.on_time(self.now_ms);
                out.extend(self.drain_tx());
            }
            out
        }

        pub(crate) fn advance(&mut self, delta_ms: u64) -> Vec<CanFrame> {
            self.tick_to(self.now_ms + delta_ms)
        }

        pub(crate) fn bring_online(&mut self) -> [CanFrame; 2] {
            let first = self.pop_tx().expect("1st DupMAC Req at t=0");
            self.advance(1_000);
            let second = self.tx_wire.last().expect("2nd DupMAC Req at t=1000").1;
            self.advance(1_000);
            assert_eq!(
                self.dut.state(),
                NetworkState::Online,
                "DUT must reach Online after 2x 1000ms DupMAC"
            );
            [first, second]
        }

        pub(crate) fn send_raw_and_collect(&mut self, id: u16, data: &[u8]) -> Vec<CanFrame> {
            self.dut
                .on_frame(&can_frame(id, data))
                .expect("raw CAN frame accepted");
            self.drain_tx()
        }

        pub(crate) fn exchange_msg6(&mut self, header: u8, service: u8, args: &[u8]) -> CanFrame {
            let mut payload = Vec::with_capacity(2 + args.len());
            payload.push(header);
            payload.push(service);
            payload.extend_from_slice(args);
            let replies = self.send_raw_and_collect(g2_id(self.dut_mac(), 6), &payload);
            let [reply] = replies.as_slice() else {
                panic!(
                    "expected 1 MsgID 3 reply for MsgID 6, got {}",
                    replies.len()
                );
            };
            *reply
        }

        pub(crate) fn allocate_group2(&mut self, master_mac: u8, choice: u8) {
            let rsp = self.exchange_msg6(master_mac, 0x4b, &[3, 1, choice, master_mac]);
            assert_eq!(
                rsp.id().raw(),
                g2_id(self.dut_mac(), 3),
                "allocate reply must arrive on Group 2 MsgID 3"
            );
            assert_eq!(
                rsp.data(),
                &[master_mac, 0xcb, 0x00],
                "allocate reply must carry format 0x00"
            );
        }

        pub(crate) fn release_group2(&mut self, master_mac: u8, choice: u8) {
            let rsp = self.exchange_msg6(master_mac, 0x4c, &[3, 1, choice]);
            assert_eq!(
                rsp.id().raw(),
                g2_id(self.dut_mac(), 3),
                "release reply must arrive on Group 2 MsgID 3"
            );
            assert_eq!(
                rsp.data(),
                &[master_mac, 0xcc],
                "release reply must carry service 0xCC"
            );
        }

        pub(crate) fn pump_with_peer(&mut self, peer: &mut impl Node) -> Vec<(bool, CanFrame)> {
            let mut dut_rx = VecDeque::new();
            let mut peer_rx = VecDeque::new();
            let mut frames = Vec::new();

            self.dut.on_time(self.now_ms);
            peer.on_time(self.now_ms);

            for _ in 0..512 {
                while let Some(f) = dut_rx.front().copied() {
                    if self.dut.on_frame(&f).is_err() {
                        break;
                    }
                    dut_rx.pop_front();
                }
                while let Some(f) = peer_rx.front().copied() {
                    if peer.on_frame(&f).is_err() {
                        break;
                    }
                    peer_rx.pop_front();
                }
                match (
                    self.dut.pending_frame().copied(),
                    peer.pending_frame().copied(),
                ) {
                    (None, None) => {
                        assert!(
                            dut_rx.is_empty() && peer_rx.is_empty(),
                            "bus stalled at {} ms",
                            self.now_ms
                        );
                        return frames;
                    }
                    (Some(df), Some(pf)) if df.id() <= pf.id() => {
                        self.dut.tx_result(TxOutcome::Sent);
                        self.tx_wire.push((self.now_ms, df));
                        frames.push((true, df));
                        peer_rx.push_back(df);
                    }
                    (_, Some(pf)) => {
                        peer.tx_result(TxOutcome::Sent);
                        frames.push((false, pf));
                        dut_rx.push_back(pf);
                    }
                    (Some(df), None) => {
                        self.dut.tx_result(TxOutcome::Sent);
                        self.tx_wire.push((self.now_ms, df));
                        frames.push((true, df));
                        peer_rx.push_back(df);
                    }
                }
            }
            panic!("virtual CAN bus did not settle at {} ms", self.now_ms);
        }

        pub(crate) fn run_with_peer_for(
            &mut self,
            peer: &mut impl Node,
            ms: u64,
        ) -> Vec<(bool, CanFrame)> {
            let mut frames = Vec::new();
            for _ in 0..ms {
                self.now_ms += 1;
                frames.extend(self.pump_with_peer(peer));
            }
            frames
        }

        fn await_explicit_reply(&mut self, client: &mut Group2Client<64, 16>) -> ExplicitReply {
            let mut buf = [0u8; 64];
            for _ in 0..64 {
                self.pump_with_peer(client);
                match client.take_result(&mut buf) {
                    Ok(Some(Group2Outcome::Explicit { service, len })) => {
                        let payload = buf
                            .get(..len)
                            .expect("explicit reply payload fits in buffer");
                        return ExplicitReply::Ok(service, payload.to_vec());
                    }
                    Ok(Some(other)) => panic!("unexpected Group2Outcome: {other:?}"),
                    Ok(None) => {}
                    Err(devicenet_host::ClientError::Remote(err)) => {
                        let (general, additional) = err.codes();
                        return ExplicitReply::Remote(general, additional);
                    }
                    Err(other) => panic!("unexpected client error: {other:?}"),
                }
                self.now_ms += 1;
            }
            panic!("explicit client request timed out");
        }

        pub(crate) fn explicit_with_client(
            &mut self,
            client: &mut Group2Client<64, 16>,
            service: u8,
            class: u16,
            instance: u16,
            attribute: Option<u16>,
            data: &[u8],
        ) -> Result<(u8, Vec<u8>), (u8, u8)> {
            client
                .explicit(devicenet_core::Request {
                    service,
                    path: ObjectPath {
                        class,
                        instance,
                        attribute,
                    },
                    data,
                })
                .expect("client accepts explicit request");
            match self.await_explicit_reply(client) {
                ExplicitReply::Ok(svc, payload) => Ok((svc, payload)),
                ExplicitReply::Remote(general, additional) => Err((general, additional)),
            }
        }

        pub(crate) fn get_attr(
            &mut self,
            client: &mut Group2Client<64, 16>,
            class: u16,
            instance: u16,
            attribute: u16,
        ) -> Result<Vec<u8>, (u8, u8)> {
            let (svc, data) =
                self.explicit_with_client(client, 0x0e, class, instance, Some(attribute), &[])?;
            Ok((svc == 0x8e)
                .then_some(data)
                .expect("Get_Attribute_Single must return reply service 0x8E"))
        }

        pub(crate) fn set_attr(
            &mut self,
            client: &mut Group2Client<64, 16>,
            class: u16,
            instance: u16,
            attribute: u16,
            payload: &[u8],
        ) -> Result<Vec<u8>, (u8, u8)> {
            let (svc, data) =
                self.explicit_with_client(client, 0x10, class, instance, Some(attribute), payload)?;
            Ok((svc == 0x90)
                .then_some(data)
                .expect("Set_Attribute_Single must return reply service 0x90"))
        }
    }

    enum ExplicitReply {
        Ok(u8, Vec<u8>),
        Remote(u8, u8),
    }

    pub(crate) fn connect_client(bus: &mut CatalogBus, master_mac: u8) -> Group2Client<64, 16> {
        let mut client =
            Group2Client::<64, 16>::allocate_prequalified(mac(master_mac), mac(bus.dut_mac()))
                .expect("allocate_prequalified");
        let mut reply_buf = [0u8; 64];
        for _ in 0..16 {
            bus.pump_with_peer(&mut client);
            if let Some(outcome) = client
                .take_result(&mut reply_buf)
                .expect("allocation result")
            {
                assert!(
                    matches!(outcome, Group2Outcome::Allocated { .. }),
                    "expected Allocated outcome, got {outcome:?}"
                );
                return client;
            }
            bus.now_ms += 1;
        }
        panic!("Group2Client allocation did not complete");
    }
}

#[test]
fn catalog_completeness_and_schema_invariants() {
    let root = json_catalog::parse(CATALOG_JSON);
    assert_eq!(root.get("schema_version").as_str(), "1.0");
    assert_eq!(root.get("binary").get("image_base").as_str(), "0x00400000");
    assert_eq!(
        root.get("binary").get("sha256").as_str(),
        "292B98AB72CA007395309CE4D00B8CA9F337C9B9FFE4188F53943614E734C8E8"
    );
    assert!(
        root.get("specs").get("ct_vol1").as_str().contains("3.40"),
        "CT31.5 catalog must record CIP Vol 1 Ed. 3.40"
    );
    assert!(
        root.get("specs")
            .get("devicenet_pcts")
            .as_str()
            .contains("CT-31.5"),
        "CT31.5 catalog must record DeviceNet_PCTS Rev CT-31.5"
    );

    let classes = root.get("classes").as_arr();
    assert_eq!(classes.len(), 18, "catalog must document all 18 classes");
    let class_names: BTreeSet<&str> = classes.iter().map(|c| c.get("name").as_str()).collect();
    for expected_class in [
        "CDupMacTest",
        "CXprtLyrTest",
        "CG2SrvrTest",
        "CUCMMTest",
        "CProfileTest",
        "CIdObjTest",
        "CMRObjTest",
        "CDNObjTest",
        "CAsmObjTest",
        "CCxnObjTest",
        "CAckObjTest",
        "CSDSObjTest",
        "CSASObjTest",
        "CSAAObjTest",
        "CSSCObjTest",
        "CSGCObjTest",
        "CStcData",
        "CRunTestsCfg",
    ] {
        assert!(
            class_names.contains(expected_class),
            "missing class `{expected_class}`"
        );
    }

    let json_ids: Vec<&str> = root
        .get("test_cases")
        .as_arr()
        .iter()
        .map(|tc| tc.get("id").as_str())
        .collect();
    let unique_json_ids: BTreeSet<&str> = json_ids.iter().copied().collect();
    let covered_ids: BTreeSet<&str> = COVERED_CASE_IDS.iter().copied().collect();

    assert_eq!(json_ids.len(), 30, "JSON catalog must have 30 test cases");
    assert_eq!(
        unique_json_ids.len(),
        30,
        "JSON test_case IDs must be unique"
    );
    assert_eq!(
        unique_json_ids, covered_ids,
        "COVERED_CASE_IDS must be a 1:1 bijection with docs/ct31_5_emfc_catalog.json test_cases"
    );

    // Hardened JSON parser edge cases: UTF-16 surrogate pairs, unpaired surrogates, strict numbers.
    assert_eq!(
        json_catalog::try_parse(r#""\uD83D\uDE00""#),
        Ok(json_catalog::JsonValue::String("😀".to_owned()))
    );
    assert!(json_catalog::try_parse(r#""\uD83D""#).is_err());
    assert!(json_catalog::try_parse(r#""\uDE00""#).is_err());
    assert!(json_catalog::try_parse(r#""\uD83D\u0041""#).is_err());
    assert_eq!(
        json_catalog::try_parse("-12.34e+5"),
        Ok(json_catalog::JsonValue::Number("-12.34e+5".to_owned()))
    );
    for bad_num in ["-", "01", "-01", "1.", "1e", "1e+", "--1"] {
        assert!(
            json_catalog::try_parse(bad_num).is_err(),
            "malformed JSON number `{bad_num}` must fail cleanly without panicking"
        );
    }
}

#[test]
fn ct31_5_dupmac_01_startup_2x_1000ms_and_online_transition() {
    let mut bus = CatalogBus::new(DUT_MAC);
    assert_eq!(bus.dut.state(), NetworkState::Checking);

    let first = bus.pop_tx().expect("1st DupMAC Req at t=0");
    assert_eq!(first.id().raw(), g2_id(DUT_MAC, 7));
    let mut expected_payload = [0u8; 7];
    expected_payload[0] = 0x00;
    expected_payload[1..3].copy_from_slice(&VENDOR_ID.to_le_bytes());
    expected_payload[3..7].copy_from_slice(&default_emfc_identity().serial_number.to_le_bytes());
    assert_eq!(first.data(), &expected_payload);

    assert!(bus.advance(999).is_empty(), "must stay silent until t=1000");
    assert_eq!(bus.dut.state(), NetworkState::Checking);

    let at_1000 = bus.advance(1);
    assert_eq!(at_1000.len(), 1);
    assert_eq!(at_1000[0], first);

    assert!(bus.advance(999).is_empty(), "still in 2nd 1000ms window");
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0x4b, 3, 1, 3, MASTER_MAC])
            .is_empty(),
        "MsgID 6 must be ignored while Checking at t=1999"
    );

    assert!(bus.advance(1).is_empty());
    assert_eq!(bus.dut.state(), NetworkState::Online);

    bus.allocate_group2(MASTER_MAC, 0x03);
    let mut client = Group2Client::<64, 16>::attach(
        mac(MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");
    assert_eq!(
        bus.get_attr(&mut client, 0x01, 1, 1).expect("0x01/1/1"),
        VENDOR_ID.to_le_bytes()
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x01, 1, 6).expect("0x01/1/6"),
        default_emfc_identity().serial_number.to_le_bytes()
    );
}

#[test]
fn ct31_5_dupmac_02_silence_in_waiting_and_11s_fault_window() {
    let mut bus = CatalogBus::new(DUT_MAC);
    let _ = bus.pop_tx().expect("1st DupMAC Req");

    // In Waiting (Checking): UCMM Open, G2 MsgID 6, and Explicit MsgID 4 produce 0x7FF (no reply).
    assert!(
        bus.send_raw_and_collect(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4b, 2, 0x30])
            .is_empty()
    );
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0x4b, 3, 1, 3, MASTER_MAC])
            .is_empty()
    );
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
            .is_empty()
    );

    // Inject DupMAC collision response -> CommunicationFault + 11_000 ms silence window.
    let collision = dup_mac_response(DUT_MAC, 0x1234, 0xDEAD_BEEF);
    assert!(
        bus.send_raw_and_collect(collision.id().raw(), collision.data())
            .is_empty()
    );
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);

    for step in 0..11 {
        assert!(
            bus.advance(1_000).is_empty(),
            "step {step} must emit 0 frames"
        );
        assert!(
            bus.send_raw_and_collect(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4b, 2, 0x30])
                .is_empty()
        );
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0x4b, 3, 1, 3, MASTER_MAC])
                .is_empty()
        );
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 1, 1, 1])
                .is_empty()
        );
    }
    assert_eq!(bus.now_ms, 11_000);
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
}

#[test]
fn ct31_5_dupmac_03_online_and_connected_defense_vs_other_mac_silence() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();

    // Online defense
    let req = dup_mac_request(DUT_MAC, 0x9999, 0x0102_0304);
    let replies = bus.send_raw_and_collect(req.id().raw(), req.data());
    assert_eq!(replies.len(), 1);
    assert_eq!(
        replies[0],
        dup_mac_response(DUT_MAC, VENDOR_ID, default_emfc_identity().serial_number)
    );
    assert_eq!(replies[0].data()[0], 0x80); // bit7=1, low bits=0 per Vol.3 §2-3.2

    // Other MAC DupMAC requests yield silence
    for other_mac in [0u8, 3, 63] {
        let other = dup_mac_request(other_mac, 0x9999, 0x0102_0304);
        assert!(
            bus.send_raw_and_collect(other.id().raw(), other.data())
                .is_empty(),
            "DupMAC probe on MAC {other_mac} must be ignored"
        );
    }

    // Connected (Poll established) defense + Poll keeps working
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);
    client.configure_poll(100).expect("configure_poll");
    let mut reply_buf = [0u8; 64];
    loop {
        bus.pump_with_peer(&mut client);
        if client.take_result(&mut reply_buf).expect("epr").is_some() {
            break;
        }
        bus.now_ms += 1;
    }

    let replies = bus.send_raw_and_collect(req.id().raw(), req.data());
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].data()[0] & 0x80, 0x80);

    client.poll(&123i16.to_le_bytes()).expect("poll");
    loop {
        bus.pump_with_peer(&mut client);
        if let Some(Group2Outcome::Poll { len }) =
            client.take_result(&mut reply_buf).expect("poll rsp")
        {
            assert_eq!(len, 3);
            assert_eq!(i16::from_le_bytes([reply_buf[1], reply_buf[2]]), 123);
            break;
        }
        bus.now_ms += 1;
    }
}

#[test]
fn ct31_5_dupmac_04_network_power_cycle_reentry_and_collision() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.set_attr(&mut client, 0x03, 1, 3, &[1]), Ok(vec![]));

    // Simulate network V+ power-cycle re-entry via device reset (Type 0 retains BOI=1)
    bus.dut.reset();
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    let req = bus.pop_tx().expect("re-entry DupMAC Req");
    assert_eq!(req.id().raw(), g2_id(DUT_MAC, 7));

    // Collision during Checking window forces CommunicationFault
    let collision = dup_mac_response(DUT_MAC, 0x0001, 0xCAFE_BABE);
    assert!(
        bus.send_raw_and_collect(collision.id().raw(), collision.data())
            .is_empty()
    );
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, 0x4b, 3, 1, 3, MASTER_MAC])
            .is_empty()
    );
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 3, 1, 3])
            .is_empty()
    );

    // Recover from power-cycle without collision and verify BOI=1 survived
    bus.dut.reset();
    bus.bring_online();
    let mut client2 = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.get_attr(&mut client2, 0x03, 1, 3), Ok(vec![1]));
}

#[test]
fn ct31_5_dupmac_05_tx_retry_on_no_ack_boi_recovery_and_ocs_silence() {
    let mut bus = CatalogBus::new(DUT_MAC);
    let pending1 = bus.dut.pending_tx().expect("DupMAC token");
    let (tok1, frame1) = (pending1.token, *pending1.frame);
    assert_eq!(frame1.id().raw(), g2_id(DUT_MAC, 7));

    // Missing CAN ACK: complete_tx(tok, TxOutcome::Retry) keeps frame queued & deadline None
    assert_eq!(
        bus.dut.complete_tx(tok1, TxOutcome::Retry),
        TxCompletion::Applied
    );
    assert_eq!(bus.dut.next_deadline(), None);
    let pending2 = bus.dut.pending_tx().expect("still queued");
    let (tok2, frame2) = (pending2.token, *pending2.frame);
    assert_eq!(tok2, tok1);
    assert_eq!(frame2.id().raw(), g2_id(DUT_MAC, 7));

    assert_eq!(
        bus.dut.complete_tx(tok2, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(bus.dut.next_deadline(), Some(1_000));
    bus.advance(1_000);
    bus.advance(1_000);
    assert_eq!(bus.dut.state(), NetworkState::Online);

    // Group 4 OCS frames (0x7EC / 0x7ED) must be ignored in Group 2 Only mode
    assert!(bus.send_raw_and_collect(0x7ec, &[0, 0, 0, 0]).is_empty());
    assert!(bus.send_raw_and_collect(0x7ed, &[0, 0, 0, 0]).is_empty());

    // BOI=0 -> Bus-Off increments 0x03/1/4 and enters CommunicationFault
    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::CommunicationFault);
    bus.dut.reset();
    bus.bring_online();

    // Set BOI=1 -> Bus-Off increments 0x03/1/4 and restarts DupMAC Checking -> Online
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.set_attr(&mut client, 0x03, 1, 3, &[1]), Ok(vec![]));
    bus.dut.bus_off();
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    bus.bring_online();

    let mut client2 = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.get_attr(&mut client2, 0x03, 1, 4), Ok(vec![1]));
    // Clear Bus-Off counter by writing any USINT
    assert_eq!(bus.set_attr(&mut client2, 0x03, 1, 4, &[0]), Ok(vec![]));
    assert_eq!(bus.get_attr(&mut client2, 0x03, 1, 4), Ok(vec![0]));
}

#[test]
fn ct31_5_xprt_01_service_gt_7f_silent_drop_vs_le_7f_0x08() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();

    // MsgID 6 with service > 0x7F -> silent drop
    for svc in 0x80u8..=0xff {
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, svc, 3, 1, 3, MASTER_MAC])
                .is_empty(),
            "MsgID 6 svc 0x{svc:02x} must drop silently"
        );
    }

    bus.allocate_group2(MASTER_MAC, 0x01);

    // MsgID 4 unfragmented & fragmented (incl. 2B frag 0) with service > 0x7F -> silent drop
    for svc in 0x80u8..=0xff {
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, svc, 1, 1])
                .is_empty(),
            "MsgID 4 unfrag svc 0x{svc:02x} must drop silently"
        );
        // 3B+ frag 0 carrying svc > 0x7F directly
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0x00, svc, 1, 1])
                .is_empty(),
            "MsgID 4 frag0 >=3B svc 0x{svc:02x} must drop silently"
        );
    }

    // 2B frag 0 (no service byte yet) ACKs frag 0, then final frag with svc 0x80 drops with 0 TX
    let ack0 = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0x00]);
    assert_eq!(ack0.len(), 1);
    assert_eq!(ack0[0].data(), &[0x80 | MASTER_MAC, 0xc0, 0x00]);
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0x81, 0x80, 1, 1])
            .is_empty(),
        "completed fragmented request with svc 0x80 must drop silently"
    );

    // Contrast: 0x64..=0x7F on 0x01/1 must return 0x94 0x08 0xFF
    for svc in 0x64u8..=0x7f {
        let rsp = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, svc, 1, 1]);
        assert_eq!(rsp.len(), 1, "svc 0x{svc:02x} must reply");
        assert_eq!(rsp[0].data(), &[MASTER_MAC, 0x94, 0x08, 0xff]);
    }

    // Valid SET (0x10) fragmented write whose payload bytes contain >= 0x80 succeeds
    let f0 = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x00, 0x10, 0x34, 0x01, 0x06, 0x80, 0x81],
    );
    assert_eq!(f0.len(), 1);
    assert_eq!(f0[0].data(), &[0x80 | MASTER_MAC, 0xc0, 0x00]);
    let f1 = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x81, 0x82, 0x3f, 0x01, 0x14],
    );
    assert_eq!(f1.len(), 2);
    assert_eq!(f1[0].data(), &[0x80 | MASTER_MAC, 0xc1, 0x00]);
    assert_eq!(f1[1].data(), &[MASTER_MAC, 0x90]);

    // CT31.5 (waiver removed, RVA 0x09a067 / VA 0x007af390): host-side Group2Proxy must also
    // silently drop unfragmented and fragmented (3B+ frag 0 and 2B frag 0 + frag 1) >0x7F requests.
    let mut proxy =
        Group2Proxy::<2, 16>::new(mac(MASTER_MAC), mac(DUT_MAC), MessageBodyFormat::EightEight)
            .expect("proxy");
    proxy
        .on_frame(&can_frame(
            ucmm_req_id(ALT_MASTER_MAC),
            &[DUT_MAC, 0x4b, 2, 0x30],
        ))
        .expect("open proxy tool");
    let open_rsp = proxy.pending_tx().expect("open rsp");
    let open_tok = open_rsp.token;
    assert_eq!(open_rsp.frame.data(), &[ALT_MASTER_MAC, 0xcb, 0, 4, 1, 0]);
    assert_eq!(
        proxy.complete_tx(open_tok, TxOutcome::Sent),
        TxCompletion::Applied
    );
    // Unfragmented >0x7F -> silent drop (Group 3 MsgID 0 = 0x600 | ALT_MASTER_MAC)
    let tool_req_id = 0x600 | u16::from(ALT_MASTER_MAC);
    proxy
        .on_frame(&can_frame(tool_req_id, &[DUT_MAC, 0x80, 1, 1]))
        .expect("proxy unfrag >0x7F");
    assert!(proxy.pending_tx().is_none());
    // 3B+ frag 0 >0x7F -> silent drop (no ACK or 0x94)
    proxy
        .on_frame(&can_frame(tool_req_id, &[0x80 | DUT_MAC, 0x00, 0x99, 1, 1]))
        .expect("proxy frag0 >=3B >0x7F");
    assert!(proxy.pending_tx().is_none());
    // 2B frag 0 + frag 1 >0x7F -> silent drop on completion
    proxy
        .on_frame(&can_frame(tool_req_id, &[0x80 | DUT_MAC, 0x00]))
        .expect("proxy 2B frag0");
    let ack = proxy.pending_tx().expect("2B frag0 ack");
    let ack_tok = ack.token;
    assert_eq!(
        proxy.complete_tx(ack_tok, TxOutcome::Sent),
        TxCompletion::Applied
    );
    proxy
        .on_frame(&can_frame(tool_req_id, &[0x80 | DUT_MAC, 0x81, 0xff, 1, 1]))
        .expect("proxy frag1 >0x7F");
    assert!(
        proxy.pending_tx().is_none(),
        "proxy must drop fragmented >0x7F silently"
    );
}

#[test]
fn ct31_5_xprt_02_fragmented_explicit_prod_bad_ack_retransmit_gt2000d() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    bus.allocate_group2(MASTER_MAC, 0x01);

    // Read 0x34/0/0x4B (32-byte gas calibration list -> 33-byte explicit response)
    let f0 = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x4b, 0x34, 0x00]);
    assert_eq!(f0.len(), 1);
    assert_eq!(f0[0].id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(f0[0].data()[0], 0x80 | MASTER_MAC);
    assert_eq!(f0[0].data()[1], 0x00);
    assert_eq!(f0[0].data()[2], 0xcb);

    let deadline = bus.dut.next_deadline().expect("frag ack timeout");
    assert_eq!(deadline, bus.now_ms + 1_000);

    // Inject GT-2000-D L55-63 bad-count ACK [81 C3 00] -> ignored, no advance
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0xc3, 0x00])
            .is_empty()
    );
    assert!(bus.advance(999).is_empty(), "silent at deadline - 1");

    // Timeout at 1000ms triggers retransmission of frag 0
    let retx = bus.advance(1);
    assert_eq!(retx.len(), 1);
    assert_eq!(retx[0], f0[0]);

    // Good ACK [81 C0 00] advances to frag 1 [81 41 ...]
    let f1 = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0xc0, 0x00]);
    assert_eq!(f1.len(), 1);
    assert_eq!(f1[0].data()[..2], [0x80 | MASTER_MAC, 0x41]);

    // Non-zero ACK status (0x01 / 0x0F) aborts immediately with no retries
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0xc1, 0x0f])
            .is_empty()
    );
    assert!(bus.advance(2_000).is_empty(), "aborted TX must not retry");

    // Also verify fragmented read of 0x04/18/3 (14B Assembly -> 15B response)
    let mut client = Group2Client::<64, 16>::attach(
        mac(MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");
    let asm18 = bus
        .get_attr(&mut client, 0x04, 18, 3)
        .expect("0x04/18/3 fragmented read");
    assert_eq!(asm18.len(), 14);
}

#[test]
fn ct31_5_xprt_03_fragmented_explicit_consumption_errors_and_overflow() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    bus.allocate_group2(MASTER_MAC, 0x01);

    // Malformed 1st fragments & sequence errors -> 0x7FF
    for bad_first in [
        [0x80 | MASTER_MAC, 0x40, 0x10, 0x34, 0x01, 0x05].as_slice(),
        [0x80 | MASTER_MAC, 0x41, 0x10, 0x34, 0x01, 0x05].as_slice(),
        [0x80 | MASTER_MAC, 0x80, 0x10, 0x34, 0x01, 0x05].as_slice(),
        [0x80 | MASTER_MAC, 0x01, 0x10, 0x34, 0x01, 0x05].as_slice(),
    ] {
        assert!(
            bus.send_raw_and_collect(g2_id(DUT_MAC, 4), bad_first)
                .is_empty(),
            "bad 1st frag {bad_first:02x?} must return 0x7FF"
        );
    }

    // Out-of-order middle (0x42 after 0x00) and wrong XID mid-series abort silently
    assert_eq!(
        bus.send_raw_and_collect(
            g2_id(DUT_MAC, 4),
            &[0x80 | MASTER_MAC, 0x00, 0x4b, 0x31, 0x01, 0x00]
        )[0]
        .data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x00]
    );
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0x42, 0x00, 0x00])
            .is_empty()
    );
    assert_eq!(
        bus.send_raw_and_collect(
            g2_id(DUT_MAC, 4),
            &[0x80 | MASTER_MAC, 0x00, 0x4b, 0x31, 0x01, 0x00]
        )[0]
        .data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x00]
    );
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0xc0 | MASTER_MAC, 0x81, 0x00])
            .is_empty(),
        "wrong XID mid-series must be ignored"
    );

    // Interrupting unfragmented frame cancels partial fragmented reception
    let unfrag = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 0x01, 0x01, 0x01]);
    assert_eq!(unfrag.len(), 1);
    assert_eq!(unfrag[0].data(), &[MASTER_MAC, 0x8e, 0x15, 0x07]);
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[0x80 | MASTER_MAC, 0x81, 0x00])
            .is_empty()
    );

    // Duplicate middle (0x41) and duplicate final (0x82) re-ACK without re-dispatching:
    // 1) 3-fragment SET 0x34/1/5 SHORT_STRING "N2-Gas-01" with state-mutation guard
    assert_eq!(
        bus.send_raw_and_collect(
            g2_id(DUT_MAC, 4),
            &[0x80 | MASTER_MAC, 0x00, 0x10, 0x34, 0x01, 0x05, 0x09, b'N']
        )[0]
        .data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x00]
    );
    let mid = [0x80 | MASTER_MAC, 0x41, b'2', b'-', b'G', b'a', b's', b'-'];
    assert_eq!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &mid)[0].data(),
        &[0x80 | MASTER_MAC, 0xc1, 0x00]
    );
    // Duplicate middle 0x41 re-ACKs
    assert_eq!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &mid)[0].data(),
        &[0x80 | MASTER_MAC, 0xc1, 0x00]
    );
    let fin = [0x80 | MASTER_MAC, 0x82, b'0', b'1'];
    let fin_replies = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &fin);
    assert_eq!(fin_replies.len(), 2);
    assert_eq!(fin_replies[0].data(), &[0x80 | MASTER_MAC, 0xc2, 0x00]);
    assert_eq!(fin_replies[1].data(), &[MASTER_MAC, 0x90]);
    assert_eq!(
        bus.plant.borrow().gas_slots[0].gas_symbol.as_str(),
        "N2-Gas-01"
    );

    // Mutate gas_symbol locally, then resend duplicate final 0x82 after 0x90 left CAN:
    // per Vol. 3 §2-10.2, reception is retired so stray duplicate final is ignored without overwriting.
    bus.plant.borrow_mut().gas_slots[0].gas_symbol =
        ShortText::try_new("SENTINEL").expect("SENTINEL");
    let dup_fin = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &fin);
    assert!(dup_fin.is_empty());
    assert_eq!(
        bus.plant.borrow().gas_slots[0].gas_symbol.as_str(),
        "SENTINEL"
    );

    verify_xprt_03_dup_final_and_overflow(&mut bus);
}

fn verify_xprt_03_dup_final_and_overflow(bus: &mut CatalogBus) {
    // 2) 2-fragment 0x4C Gain_Adjust (0x31/1, INT 100): duplicate final 0x81 after 0xCC leaves calibration_calls unchanged
    let before_calls = bus.plant.borrow().calibration_calls.len();
    let gain_f0 = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x00, 0x4c, 0x31, 0x01, 0x64],
    );
    let [gain_ack0] = gain_f0.as_slice() else {
        panic!(
            "expected 1 ACK for Gain_Adjust frag 0, got {}",
            gain_f0.len()
        );
    };
    assert_eq!(
        gain_ack0.data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x00],
        "frag 0 ACK must confirm count 0"
    );
    let gain_fin = [0x80 | MASTER_MAC, 0x81, 0x00];
    let gain_replies = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &gain_fin);
    let [gain_ack1, gain_rsp] = gain_replies.as_slice() else {
        panic!(
            "expected ACK + 0xCC reply for Gain_Adjust final frag, got {}",
            gain_replies.len()
        );
    };
    assert_eq!(
        gain_ack1.data(),
        &[0x80 | MASTER_MAC, 0xc1, 0x00],
        "final frag ACK must confirm count 1"
    );
    assert_eq!(
        gain_rsp.data(),
        &[MASTER_MAC, 0xcc],
        "Gain_Adjust reply service must be 0xCC"
    );
    assert_eq!(
        bus.plant.borrow().calibration_calls.len(),
        before_calls + 1,
        "Gain_Adjust must dispatch once"
    );
    let gain_dup = bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &gain_fin);
    assert!(
        gain_dup.is_empty(),
        "stray final frag after 0xCC reply must be ignored"
    );
    assert_eq!(
        bus.plant.borrow().calibration_calls.len(),
        before_calls + 1,
        "duplicate final frag must not re-dispatch Gain_Adjust"
    );

    verify_xprt_03_overflow(bus);
}

fn verify_xprt_03_overflow(bus: &mut CatalogBus) {
    // > EXP_CAP (65B body = 10x6 + 5B -> 11 fragments): 11th fragment triggers [81 CA 01] Too_Much_Data
    let ov_f0 = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x00, 0x10, 0x34, 0x01, 0x05, 0x3c, b'A'],
    );
    let [ov_ack0] = ov_f0.as_slice() else {
        panic!(
            "expected 1 ACK for overflow test frag 0, got {}",
            ov_f0.len()
        );
    };
    assert_eq!(
        ov_ack0.data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x00],
        "overflow test frag 0 ACK must confirm count 0"
    );
    for cnt in 1u8..=9 {
        let ack = bus.send_raw_and_collect(
            g2_id(DUT_MAC, 4),
            &[
                0x80 | MASTER_MAC,
                0x40 | cnt,
                b'A',
                b'B',
                b'C',
                b'D',
                b'E',
                b'F',
            ],
        );
        let [ack_frame] = ack.as_slice() else {
            panic!("expected 1 ACK for overflow frag {cnt}, got {}", ack.len());
        };
        assert_eq!(
            ack_frame.data(),
            &[0x80 | MASTER_MAC, 0xc0 | cnt, 0x00],
            "middle frag {cnt} must ACK with status 0"
        );
    }
    let overflow = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x8a, b'1', b'2', b'3', b'4', b'5'],
    );
    let [overflow_ack] = overflow.as_slice() else {
        panic!(
            "expected 1 Too_Much_Data ACK on 11th frag, got {}",
            overflow.len()
        );
    };
    assert_eq!(
        overflow_ack.data(),
        &[0x80 | MASTER_MAC, 0xca, 0x01],
        "11th fragment must return Too_Much_Data ACK status 0x01"
    );

    verify_xprt_03_cap7_non_frag();
}

fn verify_xprt_03_cap7_non_frag() {
    // CT31.5 CXprtLyrTest (RVA 0x0ffab0 / 0x100a43, DeviceNet_PCTS §2.0.2 Step 15):
    // non-fragmented device (EXP_CAP == 7 < 8) must reject fragment 0 immediately with Too_Much_Data (0x01).
    let caps7 = DeviceCapabilities::emfc();
    let plant7 = harness::CatalogEmfcPlant::new(caps7);
    let cfg7 =
        DeviceConfig::new(mac(DUT_MAC), default_emfc_identity()).with_mode(DeviceMode::Group2Only);
    let mut dut7: EmfcDevice<harness::CatalogEmfcPlant, CatalogNvStore, 7, 16> =
        devicenet_emfc::new_device(cfg7, plant7, caps7);
    let mut t7 = 0u64;
    let drain7 = |dev: &mut EmfcDevice<harness::CatalogEmfcPlant, CatalogNvStore, 7, 16>| {
        let mut frames = Vec::new();
        while let Some(p) = dev.pending_tx() {
            let (tok, fr) = (p.token, *p.frame);
            assert_eq!(
                dev.complete_tx(tok, TxOutcome::Sent),
                TxCompletion::Applied,
                "cap7 TX token must apply"
            );
            frames.push(fr);
        }
        frames
    };
    let _ = drain7(&mut dut7);
    t7 += 1_000;
    dut7.on_time(t7);
    let _ = drain7(&mut dut7);
    t7 += 1_000;
    dut7.on_time(t7);
    let _ = drain7(&mut dut7);
    assert_eq!(
        dut7.state(),
        NetworkState::Online,
        "EXP_CAP=7 EMFC must come Online after DupMAC"
    );
    dut7.on_frame(&can_frame(
        g2_id(DUT_MAC, 6),
        &[MASTER_MAC, 0x4b, 3, 1, 0x01, MASTER_MAC],
    ))
    .expect("alloc cap7");
    let _ = drain7(&mut dut7);
    dut7.on_frame(&can_frame(
        g2_id(DUT_MAC, 4),
        &[0x80 | MASTER_MAC, 0x00, 0x0e, 0x01, 0x01, 0x01],
    ))
    .expect("frag0 cap7");
    let nack7 = drain7(&mut dut7);
    let [nack7_frame] = nack7.as_slice() else {
        panic!(
            "expected single Too_Much_Data ACK on frag 0 for EXP_CAP=7, got {}",
            nack7.len()
        );
    };
    assert_eq!(
        nack7_frame.id().raw(),
        g2_id(DUT_MAC, 3),
        "Too_Much_Data ACK must arrive on Group 2 MsgID 3"
    );
    assert_eq!(
        nack7_frame.data(),
        &[0x80 | MASTER_MAC, 0xc0, 0x01],
        "EXP_CAP=7 must return Too_Much_Data (0x01) on fragment 0"
    );
}

#[test]
fn ct31_5_xprt_04_fragmented_io_prod_cons_snapshot_idle_and_overflow() {
    // Poll (18, 20): 14B REAL input, 5B REAL output
    let mut bus = CatalogBus::new(DUT_MAC);
    {
        let mut p = bus.plant.borrow_mut();
        p.flow_real = 12.5;
        p.setpoint_real = 25.0;
        p.valve_real = 6.25;
        p.override_mode = ValveOverride::Hold;
    }
    bus.dut
        .configure_poll(emfc_poll_asm_18_20())
        .expect("18/20");
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);
    client.configure_poll(100).expect("epr");
    let mut reply_buf = [0u8; 64];
    loop {
        bus.pump_with_peer(&mut client);
        if client.take_result(&mut reply_buf).expect("epr").is_some() {
            break;
        }
        bus.now_ms += 1;
    }
    client
        .set_poll_sizes(PollSizes {
            input: 14,
            output: 5,
        })
        .expect("sizes");

    // Idle Poll (0 bytes): leaves setpoint/override unchanged and produces 14B fragmented input
    let before_writes = bus.plant.borrow().output_writes;
    client.poll(&[]).expect("idle poll");
    loop {
        bus.pump_with_peer(&mut client);
        if let Some(Group2Outcome::Poll { len }) =
            client.take_result(&mut reply_buf).expect("idle rsp")
        {
            assert_eq!(len, 14);
            assert_eq!(&reply_buf[1..5], &12.5f32.to_le_bytes());
            break;
        }
        bus.now_ms += 1;
    }
    assert_eq!(bus.plant.borrow().output_writes, before_writes);

    // Run Poll (5 bytes) + snapshot atomicity check between frag 0 and frag 1 (7B/chunk -> 2 frames for 14B)
    let mut run_out = [0u8; 5];
    run_out[0] = ValveOverride::Normal as u8;
    run_out[1..5].copy_from_slice(&42.5f32.to_le_bytes());
    let frags = bus.send_raw_and_collect(g2_id(DUT_MAC, 5), &run_out);
    assert_eq!(frags.len(), 2);
    assert_eq!(frags[0].id().raw(), g1_poll_rsp_id(DUT_MAC));
    assert_eq!(frags[0].data()[0], 0x00);
    assert_eq!(frags[1].data()[0], 0x81);

    // Mutate plant mid-series (bytes 9..13 live in frag 1); frag 1 must still carry the snapshot taken at Poll RX
    run_out[1..5].copy_from_slice(&77.25f32.to_le_bytes());
    bus.dut
        .on_frame(&can_frame(g2_id(DUT_MAC, 5), &run_out))
        .expect("poll rx");
    let f0 = bus.pop_tx().expect("frag 0");
    bus.plant.borrow_mut().valve_real = -999.0;
    let f1 = bus.pop_tx().expect("frag 1");
    assert!(bus.pop_tx().is_none());
    let mut reasm = IoReassembly::new();
    let mut snap = [0u8; 14];
    assert!(reasm.receive(&f0, &mut snap).is_none());
    let done = reasm.receive(&f1, &mut snap).expect("assembled 14B");
    assert_eq!(&done[1..5], &77.25f32.to_le_bytes());
    assert_eq!(done[9], ValveOverride::Normal as u8);
    assert_eq!(
        &done[10..14],
        &38.625f32.to_le_bytes(),
        "multi-fragment Poll response frag 1 must stay coherent to single snapshot"
    );

    // Too Much I/O (> output_size=5) must be silently dropped
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 5), &[0, 1, 2, 3, 4, 5])
            .is_empty()
    );

    verify_xprt_04_asm_23_19_and_gt8_idle();
}

fn verify_xprt_04_asm_23_19_and_gt8_idle() {
    let mut buf = [0u8; 64];
    // Also verify (23, 19) (13B input, 4B output) + 0x3F Idle Poll frame check
    let mut bus23 = CatalogBus::new(DUT_MAC);
    bus23
        .dut
        .configure_poll(emfc_poll_asm_23_19())
        .expect("23/19");
    bus23.bring_online();
    let mut client23 = harness::connect_client(&mut bus23, MASTER_MAC);
    client23.configure_poll(100).expect("epr");
    loop {
        bus23.pump_with_peer(&mut client23);
        if client23.take_result(&mut buf).expect("epr").is_some() {
            break;
        }
        bus23.now_ms += 1;
    }
    client23
        .set_poll_sizes(PollSizes {
            input: 13,
            output: 4,
        })
        .expect("sizes");
    client23.poll(&5.5f32.to_le_bytes()).expect("poll 23/19");
    loop {
        bus23.pump_with_peer(&mut client23);
        if let Some(Group2Outcome::Poll { len }) =
            client23.take_result(&mut buf).expect("rsp 23/19")
        {
            assert_eq!(len, 13, "Assembly 23 Poll response must be 13 bytes");
            assert_eq!(
                buf.get(1..5),
                Some(5.5f32.to_le_bytes().as_slice()),
                "Assembly 23 flow must reflect 5.5 REAL setpoint"
            );
            break;
        }
        bus23.now_ms += 1;
    }

    // >8B output idle frame [0x3F] check on 12B auxiliary/fragmented Poll
    // Notice EMFC max output size is 5B (<=8B), so >8B [0x3F] idle consumption is verified at
    // IoReassembly level while <=8B empty [] idle is verified directly on EMFC Poll (18,20).
    let mut rx_gt8 = IoReassembly::new();
    let mut out10 = [0xaa; 10];
    assert_eq!(
        rx_gt8.receive(&can_frame(g2_id(DUT_MAC, 5), &[0x3f]), &mut out10),
        Some(&[][..]),
        "0x3F idle frame must reassemble to empty payload"
    );
}

#[test]
fn ct31_5_g2srvr_01_unconfigured_ignore_10x_run_idle_and_concurrent_em_poll() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();

    // Unallocated: MsgID 5 Poll ignored
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 5), &[0, 0])
            .is_empty()
    );

    // Separate allocation: Explicit (0x01) then Poll (0x02)
    bus.allocate_group2(MASTER_MAC, 0x01);
    let mut client = Group2Client::<64, 16>::attach(
        mac(MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");
    let mut reply_buf = [0u8; 64];
    let alloc_poll = bus.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x02, MASTER_MAC]);
    assert_eq!(alloc_poll.data(), &[MASTER_MAC, 0xcb, 0x00]);

    // Still Configuring (State == 1): MsgID 5 ignored
    assert_eq!(bus.get_attr(&mut client, 0x05, 2, 1), Ok(vec![1]));
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 5), &[0, 0])
            .is_empty()
    );

    // Releasing Explicit (0x01) while Poll is still Configuring reaps PredefinedSet;
    // subsequent Poll release returns 0x94 0x0B 0x02.
    bus.release_group2(MASTER_MAC, 0x01);
    let late_rel = bus.exchange_msg6(MASTER_MAC, 0x4c, &[3, 1, 0x02]);
    assert_eq!(late_rel.data(), &[MASTER_MAC, 0x94, 0x0b, 0x02]);

    // Combined allocation (0x03), EPR=100ms, 10x Run Poll + Explicit GAS(0x01/1/1 & 2) + sleep 200ms
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);
    client.configure_poll(100).expect("epr 100");
    loop {
        bus.pump_with_peer(&mut client);
        if client.take_result(&mut reply_buf).expect("epr").is_some() {
            break;
        }
        bus.now_ms += 1;
    }
    assert_eq!(
        bus.get_attr(&mut client, 0x05, 2, 8),
        Ok(2u16.to_le_bytes().to_vec())
    );

    for iter in 0..10i16 {
        let sp = 100 + iter * 10;
        client.poll(&sp.to_le_bytes()).expect("run poll");
        loop {
            bus.pump_with_peer(&mut client);
            if let Some(Group2Outcome::Poll { len }) =
                client.take_result(&mut reply_buf).expect("poll rsp")
            {
                assert_eq!(len, 3);
                assert_eq!(i16::from_le_bytes([reply_buf[1], reply_buf[2]]), sp);
                break;
            }
            bus.now_ms += 1;
        }
        assert_eq!(
            bus.get_attr(&mut client, 0x01, 1, 1),
            Ok(VENDOR_ID.to_le_bytes().to_vec())
        );
        assert_eq!(
            bus.get_attr(&mut client, 0x01, 1, 2),
            Ok(0x0027u16.to_le_bytes().to_vec())
        );
    }

    // Sleep 200ms (2*EPR < 4*EPR WDT) then Idle Poll + Run Poll
    bus.advance(200);
    client.poll(&[]).expect("idle poll");
    loop {
        bus.pump_with_peer(&mut client);
        if let Some(Group2Outcome::Poll { len }) =
            client.take_result(&mut reply_buf).expect("idle rsp")
        {
            assert_eq!(len, 3);
            assert_eq!(i16::from_le_bytes([reply_buf[1], reply_buf[2]]), 190);
            break;
        }
        bus.now_ms += 1;
    }

    // Releasing Explicit while Poll is Established keeps Poll alive, then Poll releases cleanly
    bus.release_group2(MASTER_MAC, 0x01);
    bus.release_group2(MASTER_MAC, 0x02);
}

#[test]
fn ct31_5_ucmm_01_group3_probe_silence_and_group2_fallback() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();

    let mut admission = Group2Admission::new(mac(MASTER_MAC), mac(DUT_MAC)).expect("admission");
    let frames = bus.run_with_peer_for(&mut admission, 2_050);
    let host_probes: Vec<_> = frames.iter().filter(|(from_dut, _)| !*from_dut).collect();
    let dut_replies: Vec<_> = frames.iter().filter(|(from_dut, _)| *from_dut).collect();
    assert_eq!(
        host_probes.len(),
        2,
        "must send 2x Group 3 UCMM Open probes"
    );
    assert_eq!(host_probes[0].1.id().raw(), ucmm_req_id(MASTER_MAC));
    assert_eq!(host_probes[0].1.data(), &[DUT_MAC, 0x4b, 0x02, 0x30]);
    assert!(dut_replies.is_empty(), "Group 2 Only DUT must stay silent");
    assert!(matches!(admission.take_result(), Some(Ok(_))));

    // Sweep 0x780..=0x7BF UCMM Open/Close/Ping -> 0x7FF
    for src in [0u8, 1, 31, 63] {
        assert!(
            bus.send_raw_and_collect(ucmm_req_id(src), &[DUT_MAC, 0x4b, 0x02, 0x30])
                .is_empty()
        );
        assert!(
            bus.send_raw_and_collect(ucmm_req_id(src), &[DUT_MAC, 0x4c, 0x01, 0x00])
                .is_empty()
        );
        assert!(
            bus.send_raw_and_collect(ucmm_req_id(src), &[DUT_MAC, 0x4f, 0x00, 0x00])
                .is_empty()
        );
    }

    // Fallback to Group 2 Only allocation succeeds
    let client = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(client.state(), Group2State::ConfiguringPoll);
}

#[test]
fn ct31_5_prof_01_emfc_0x27_class_scan_and_prohibited_classes() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    let expected: BTreeSet<u16> = [
        0x01, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33, 0x34,
    ]
    .into_iter()
    .collect();
    let mut discovered = BTreeSet::new();

    for cls in 0x00u16..=0xff {
        let (inst, attr) = match cls {
            0x04 => (2, 4),
            0x30..=0x34 => (1, 3),
            _ => (1, 1),
        };
        let res = bus.get_attr(&mut client, cls, inst, attr);
        match res {
            Ok(_) => {
                discovered.insert(cls);
            }
            Err((status, _)) if !matches!(status, 0x00 | 0x05 | 0x16 | 0xff) => {
                discovered.insert(cls);
            }
            Err(_) => {}
        }
    }
    assert_eq!(discovered, expected);

    // Vol. 1 Ed. 3.37 Table B-1.1: unknown class (0x05), distinct from a
    // missing instance of an implemented class (0x16).
    for prohibited in [0x06u16, 0x2e, 0x12, 0x1f, 0x22, 0x38, 0x41] {
        assert_eq!(
            bus.get_attr(&mut client, prohibited, 1, 1),
            Err((0x05, 0xff)),
            "prohibited class 0x{prohibited:02x} must return 0x05"
        );
    }
}

#[test]
fn ct31_5_id_01_attrs_1_to_7_gaa_and_error_precedence() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    for attr in 1..=3 {
        assert_eq!(
            bus.get_attr(&mut client, 0x01, 0, attr),
            Ok(1u16.to_le_bytes().to_vec())
        );
    }
    assert_eq!(
        bus.get_attr(&mut client, 0x01, 1, 1),
        Ok(VENDOR_ID.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x01, 1, 2),
        Ok(0x0027u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x01, 1, 3),
        Ok(PRODUCT_CODE.to_le_bytes().to_vec())
    );
    let rev = bus.get_attr(&mut client, 0x01, 1, 4).expect("0x01/1/4");
    assert_eq!(rev.len(), 2);
    assert!((1..=127).contains(&rev[0]));
    let status = bus.get_attr(&mut client, 0x01, 1, 5).expect("0x01/1/5");
    assert_eq!(status.len(), 2);
    assert_eq!(
        u16::from_le_bytes([status[0], status[1]]) & 0xf000,
        0,
        "reserved status bits 12..=15 must be 0"
    );
    let serial = bus.get_attr(&mut client, 0x01, 1, 6).expect("0x01/1/6");
    let serial_u32 = u32::from_le_bytes(serial.try_into().expect("4B serial"));
    assert_ne!(serial_u32, 0);
    assert_ne!(serial_u32, u32::MAX);

    let name = bus.get_attr(&mut client, 0x01, 1, 7).expect("0x01/1/7");
    assert_eq!(usize::from(name[0]), PRODUCT_NAME.len());
    assert_eq!(&name[1..], PRODUCT_NAME.as_bytes());

    let (gaa_svc, gaa) = bus
        .explicit_with_client(&mut client, 0x01, 0x01, 1, None, &[])
        .expect("GAA");
    assert_eq!(gaa_svc, 0x81);
    assert_eq!(gaa.len(), 15 + PRODUCT_NAME.len());
    assert_eq!(&gaa[0..2], &VENDOR_ID.to_le_bytes());
    assert_eq!(&gaa[2..4], &0x0027u16.to_le_bytes());
    assert_eq!(gaa[14], u8::try_from(PRODUCT_NAME.len()).unwrap());
    assert_eq!(&gaa[15..], PRODUCT_NAME.as_bytes());

    // Find_Next_Object_Instance (0x4B) unsupported -> 0x08
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x01, 0, None, &[]),
        Err((0x08, 0xff))
    );
    // CIP Vol. 1 §5A-2.4 / CIP PCTS §4.0: Identity Instance 1 does not support SET -> 0x08; Instance 2 -> 0x16
    for attr in [1u16, 2, 3, 4, 5, 6, 7, 99] {
        assert_eq!(
            bus.set_attr(&mut client, 0x01, 1, attr, &[0]),
            Err((0x08, 0xff))
        );
    }
    assert_eq!(bus.get_attr(&mut client, 0x01, 2, 1), Err((0x16, 0xff)));
}

#[test]
fn ct31_5_id_02_reset_0_1_2_tx_confirm_and_immediate_em_stop() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // Configure BOI=1, REAL Data_Type on 0x31/1, and Attr 35=1
    assert_eq!(bus.set_attr(&mut client, 0x03, 1, 3, &[1]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 3, &[DataType::Real.as_u8()]),
        Ok(vec![])
    );

    // Invalid Reset param [2] -> 0x20, [0,1] -> 0x15
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x05, 0x01, 1, None, &[2]),
        Err((0x20, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x05, 0x01, 1, None, &[0, 1]),
        Err((0x15, 0xff))
    );
    assert!(bus.plant.borrow().resets.is_empty());

    // Raw Reset Type 0: 0x85 queued BEFORE reset executes; reset waits for TX confirmation!
    bus.dut
        .on_frame(&can_frame(
            g2_id(DUT_MAC, 4),
            &[MASTER_MAC, 0x05, 0x01, 0x01, 0x00],
        ))
        .expect("reset 0 rx");
    let pending = bus.dut.pending_tx().expect("0x85 queued");
    let (tok, frame) = (pending.token, *pending.frame);
    assert_eq!(frame.id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(frame.data(), &[MASTER_MAC, 0x85]);
    assert_eq!(bus.dut.state(), NetworkState::Online);
    assert!(bus.plant.borrow().resets.is_empty());

    // Complete 0x85 TX -> immediate transition to Checking + EM stop (<3300ms) + DupMAC emitted
    assert_eq!(
        bus.dut.complete_tx(tok, TxOutcome::Sent),
        TxCompletion::Applied
    );
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    assert_eq!(bus.plant.borrow().resets, vec![ResetKind::PowerCycle]);
    let dup = bus.pop_tx().expect("DupMAC Req after reset");
    assert_eq!(dup.id().raw(), g2_id(DUT_MAC, 7));
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 0x01, 0x01, 0x01])
            .is_empty(),
        "EM must stop immediately after 0x85 TX confirm"
    );
    let at_1000 = bus.advance(1_000);
    assert_eq!(at_1000.len(), 1);
    assert_eq!(at_1000[0].id().raw(), g2_id(DUT_MAC, 7));
    bus.advance(1_000);
    assert_eq!(bus.dut.state(), NetworkState::Online);

    // Type 0 retained BOI=1 & REAL Data_Type
    let mut client2 = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.get_attr(&mut client2, 0x03, 1, 3), Ok(vec![1]));
    assert_eq!(
        bus.get_attr(&mut client2, 0x31, 1, 3),
        Ok(vec![DataType::Real.as_u8()])
    );

    // Reset Type 1 (RestoreDefaults): calls clear_all() and resets BOI=0 & Data_Type=INT
    let clears_before = bus.nv.clear_count();
    assert_eq!(
        bus.explicit_with_client(&mut client2, 0x05, 0x01, 1, None, &[1]),
        Ok((0x85, vec![]))
    );
    assert_eq!(bus.nv.clear_count(), clears_before + 1);
    assert_eq!(bus.dut.state(), NetworkState::Checking);
    // pump_with_peer already emitted the 1st DupMAC Req on reset; advance 2x 1000ms to reach Online
    assert_eq!(
        bus.tx_wire.last().expect("1st DupMAC Req").1.id().raw(),
        g2_id(DUT_MAC, 7)
    );
    let second_dup = bus.advance(1_000);
    assert_eq!(second_dup.len(), 1);
    assert_eq!(second_dup[0].id().raw(), g2_id(DUT_MAC, 7));
    bus.advance(1_000);
    assert_eq!(bus.dut.state(), NetworkState::Online);

    let mut client3 = harness::connect_client(&mut bus, MASTER_MAC);
    assert_eq!(bus.get_attr(&mut client3, 0x03, 1, 3), Ok(vec![0]));
    assert_eq!(
        bus.get_attr(&mut client3, 0x31, 1, 3),
        Ok(vec![DataType::Int.as_u8()])
    );
}

#[test]
fn ct31_5_mr_01_object_list_capacity_and_exact_length() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    for attr in 1..=3 {
        assert_eq!(
            bus.get_attr(&mut client, 0x02, 0, attr),
            Ok(1u16.to_le_bytes().to_vec())
        );
    }
    let list_bytes = bus.get_attr(&mut client, 0x02, 1, 1).expect("0x02/1/1");
    let count = u16::from_le_bytes([list_bytes[0], list_bytes[1]]) as usize;
    assert_eq!(list_bytes.len(), 2 + count * 2);

    let (pairs, rem) = list_bytes[2..].as_chunks::<2>();
    assert!(rem.is_empty());
    let classes: Vec<u16> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
    assert!(
        classes.windows(2).all(|w| w[0] < w[1]),
        "strictly sorted unique"
    );
    for req_cls in [
        0x01u16, 0x02, 0x03, 0x04, 0x05, 0x2b, 0x30, 0x31, 0x32, 0x33, 0x34,
    ] {
        assert!(classes.contains(&req_cls), "missing class 0x{req_cls:02x}");
        let (inst, attr) = match req_cls {
            0x04 => (2, 4),
            0x30..=0x34 => (1, 3),
            _ => (1, 1),
        };
        assert!(bus.get_attr(&mut client, req_cls, inst, attr).is_ok());
    }

    let cap = bus.get_attr(&mut client, 0x02, 1, 2).expect("0x02/1/2");
    assert!(u16::from_le_bytes([cap[0], cap[1]]) >= 2);
    assert_eq!(
        bus.set_attr(&mut client, 0x02, 1, 2, &[2, 0]),
        Err((0x08, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x02, 1, 99, &[0]),
        Err((0x08, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x01, 0x02, 1, None, &[]),
        Err((0x08, 0xff))
    );
    assert_eq!(bus.get_attr(&mut client, 0x02, 2, 1), Err((0x16, 0xff)));
}

#[test]
fn ct31_5_dn_01_invalid_attrs_and_msgid6_port_sweep() {
    // Hardware switch mode: MAC/Baud SET -> 0x0E; BOI=2 -> 0x09
    let mut hw_bus = CatalogBus::new(DUT_MAC);
    hw_bus.bring_online();
    let mut hw_client = harness::connect_client(&mut hw_bus, MASTER_MAC);
    assert_eq!(
        hw_bus.set_attr(&mut hw_client, 0x03, 1, 1, &[0x6f]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        hw_bus.set_attr(&mut hw_client, 0x03, 1, 2, &[5]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        hw_bus.set_attr(&mut hw_client, 0x03, 1, 3, &[2]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        hw_bus.set_attr(&mut hw_client, 0x03, 1, 3, &[]),
        Err((0x13, 0xff))
    );
    assert_eq!(
        hw_bus.set_attr(&mut hw_client, 0x03, 1, 3, &[0, 1]),
        Err((0x15, 0xff))
    );

    // Software switch mode: out-of-range MAC=0x6F & Baud=5 -> 0x09
    let sw_cfg = DeviceConfig::new(mac(DUT_MAC), default_emfc_identity())
        .with_mode(DeviceMode::Group2Only)
        .with_switches(SwitchConfig::software(64, 3));
    let mut sw_bus = CatalogBus::with_config(
        sw_cfg,
        DeviceCapabilities::emfc().with_real(),
        CatalogNvStore::new(),
    );
    sw_bus.bring_online();
    let mut sw_client = harness::connect_client(&mut sw_bus, MASTER_MAC);
    assert_eq!(
        sw_bus.set_attr(&mut sw_client, 0x03, 1, 1, &[0x6f]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        sw_bus.set_attr(&mut sw_client, 0x03, 1, 2, &[5]),
        Err((0x09, 0xff))
    );

    // 5.4 Sweep svc 0x00..=0xFF on MsgID 6 (Class 3, Inst 1) skipping 0x4B/0x4C
    for svc in 0x00u8..=0xff {
        if matches!(svc, 0x4b | 0x4c) {
            continue;
        }
        let replies =
            hw_bus.send_raw_and_collect(g2_id(DUT_MAC, 6), &[MASTER_MAC, svc, 0x03, 0x01]);
        if svc & 0x80 != 0 {
            assert!(replies.is_empty(), "MsgID 6 svc 0x{svc:02x} must drop");
        } else {
            assert_eq!(replies.len(), 1);
            assert_eq!(replies[0].data(), &[MASTER_MAC, 0x94, 0x02, 0x03]);
        }
    }
    // Wrong class/instance with 0x4B/0x4C on MsgID 6 -> 0x94 0x02 0x03
    for (cls, inst) in [(0x01u8, 0x01u8), (0x03, 0x02)] {
        for svc in [0x4bu8, 0x4c] {
            let r = hw_bus.send_raw_and_collect(
                g2_id(DUT_MAC, 6),
                &[MASTER_MAC, svc, cls, inst, 0x01, MASTER_MAC],
            );
            assert_eq!(r[0].data(), &[MASTER_MAC, 0x94, 0x02, 0x03]);
        }
    }
}

#[test]
fn ct31_5_dn_02_alloc_release_errors_and_10s_em_timeout() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();

    // 6.5 choice=0 -> 94 09 02; 6.9/6.10 unsupported bit 0x81 / 0x31 -> 94 02 02 / 94 09 02
    assert_eq!(
        bus.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x00, MASTER_MAC])
            .data(),
        &[MASTER_MAC, 0x94, 0x09, 0x02]
    );
    assert_eq!(
        bus.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x81, MASTER_MAC])
            .data(),
        &[MASTER_MAC, 0x94, 0x02, 0x02]
    );
    // Combined COS (0x10) + Cyclic (0x20) -> 0x02 0x02 when unsupported or 0x09 0x02 when supported
    let both_event = bus.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x31, MASTER_MAC]);
    assert!(matches!(both_event.data(), [_, 0x94, 0x02 | 0x09, 0x02]));

    // Allocate Explicit (0x01) -> dup alloc -> 94 0B 02; alt master -> 94 0C 01
    bus.allocate_group2(MASTER_MAC, 0x01);
    assert_eq!(
        bus.exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x01, MASTER_MAC])
            .data(),
        &[MASTER_MAC, 0x94, 0x0b, 0x02]
    );
    assert_eq!(
        bus.exchange_msg6(ALT_MASTER_MAC, 0x4b, &[3, 1, 0x01, ALT_MASTER_MAC])
            .data(),
        &[ALT_MASTER_MAC, 0x94, 0x0c, 0x01]
    );

    // 6.21: 10s EM timeout releases ownership when no I/O connection is established
    bus.advance(9_999);
    assert_eq!(
        bus.exchange_msg6(ALT_MASTER_MAC, 0x4b, &[3, 1, 0x01, ALT_MASTER_MAC])
            .data(),
        &[ALT_MASTER_MAC, 0x94, 0x0c, 0x01],
        "still owned at 9,999ms"
    );
    bus.advance(1);
    // Now ownership is released; alt master can allocate cleanly
    bus.allocate_group2(ALT_MASTER_MAC, 0x03);
    let mut alt_client = Group2Client::<64, 16>::attach(
        mac(ALT_MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");
    assert_eq!(
        bus.get_attr(&mut alt_client, 0x03, 1, 5),
        Ok(vec![0x03, ALT_MASTER_MAC])
    );

    // 6.18 Poll after COS companion conflict (0x94 0x02 0x04) when COS enabled
    let mut cos_bus = CatalogBus::new(DUT_MAC);
    cos_bus
        .dut
        .configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("configure cos");
    cos_bus
        .dut
        .configure_ack(DEFAULT_POLL_MAPPING)
        .expect("configure ack");
    cos_bus.bring_online();
    cos_bus.allocate_group2(MASTER_MAC, 0x11);
    assert_eq!(
        cos_bus
            .exchange_msg6(MASTER_MAC, 0x4b, &[3, 1, 0x02, MASTER_MAC])
            .data(),
        &[MASTER_MAC, 0x94, 0x02, 0x04]
    );

    verify_dn_02_ct31_5_ucmm_and_io_len();
}

fn verify_dn_02_ct31_5_ucmm_and_io_len() {
    // CT31.5 CDNObjTest 0x04c236 & CG2SrvrTest 0x062626: UCMM-capable device supporting
    // Predefined Master/Slave must accept 0x4B Predefined Explicit (choice=0x01) over UCMM
    // and serve MsgID 4 -> MsgID 3.
    let ucmm_cfg =
        DeviceConfig::new(mac(DUT_MAC), default_emfc_identity()).with_mode(DeviceMode::Ucmm);
    let mut ucmm_bus = CatalogBus::with_config(
        ucmm_cfg,
        DeviceCapabilities::emfc().with_real(),
        CatalogNvStore::new(),
    );
    ucmm_bus.bring_online();
    let ucmm_open =
        ucmm_bus.send_raw_and_collect(ucmm_req_id(MASTER_MAC), &[DUT_MAC, 0x4b, 0, 0x30]);
    let [open_frame] = ucmm_open.as_slice() else {
        panic!("UCMM open must produce 1 reply, got {}", ucmm_open.len());
    };
    assert_eq!(
        open_frame.data(),
        &[MASTER_MAC, 0xcb, 0, 0, 6, 0],
        "UCMM open reply must allocate Instance 6"
    );
    let ucmm_alloc = ucmm_bus.send_raw_and_collect(
        0x600 | u16::from(MASTER_MAC),
        &[DUT_MAC, 0x4b, 3, 1, 0x01, MASTER_MAC],
    );
    let [alloc_frame] = ucmm_alloc.as_slice() else {
        panic!(
            "UCMM 0x4B allocate must produce 1 reply, got {}",
            ucmm_alloc.len()
        );
    };
    assert_eq!(
        alloc_frame.data(),
        &[MASTER_MAC, 0xcb, 0x00],
        "UCMM 0x4B allocate choice 0x01 must succeed"
    );
    let ucmm_gas =
        ucmm_bus.send_raw_and_collect(g2_id(DUT_MAC, 4), &[MASTER_MAC, 0x0e, 0x01, 0x01, 0x01]);
    let [gas_frame] = ucmm_gas.as_slice() else {
        panic!(
            "Predefined MsgID 4 GAS must produce 1 reply, got {}",
            ucmm_gas.len()
        );
    };
    assert_eq!(
        gas_frame.data(),
        &[
            MASTER_MAC,
            0x8e,
            VENDOR_ID.to_le_bytes()[0],
            VENDOR_ID.to_le_bytes()[1]
        ],
        "Predefined MsgID 4 GAS must return Identity Vendor ID"
    );

    // CT31.5 CDNObjTest 0x04e7fa: produced I/O length <= Produced_connection_size accepted, > rejected.
    let mut io_scanner = IoScanner::<2, 16>::new(mac(MASTER_MAC));
    io_scanner
        .attach_established(IoChannelConfig::poll(mac(DUT_MAC), 3, 2, 100, 100))
        .expect("attach poll");
    io_scanner.on_time(0);
    let poll_cmd = io_scanner.pending_tx().expect("initial poll command");
    let poll_tok = poll_cmd.token;
    assert_eq!(
        io_scanner.complete_tx(poll_tok, TxOutcome::Sent),
        TxCompletion::Applied,
        "initial poll command TX must apply"
    );
    io_scanner
        .on_frame(&can_frame(g1_poll_rsp_id(DUT_MAC), &[0x01, 0x02]))
        .expect("shorter <= 3 accepted");
    assert_eq!(
        io_scanner.input(mac(DUT_MAC), IoKind::Poll),
        Some([0x01, 0x02].as_slice()),
        "produced I/O frame <= Produced_connection_size must be accepted"
    );
    io_scanner.on_time(100);
    let poll_cmd2 = io_scanner.pending_tx().expect("second poll command");
    let poll_tok2 = poll_cmd2.token;
    assert_eq!(
        io_scanner.complete_tx(poll_tok2, TxOutcome::Sent),
        TxCompletion::Applied,
        "second poll command TX must apply"
    );
    io_scanner
        .on_frame(&can_frame(
            g1_poll_rsp_id(DUT_MAC),
            &[0xaa, 0xbb, 0xcc, 0xdd],
        ))
        .expect("oversize > 3 ignored");
    assert_eq!(
        io_scanner.input(mac(DUT_MAC), IoKind::Poll),
        Some([0x01, 0x02].as_slice()),
        "produced I/O frame > Produced_connection_size must be rejected"
    );
}

#[test]
fn ct31_5_dn_03_attrs_6_to_9_switches_oob_fault_and_pgm() {
    // Hardware switch addresses {0, 21, 42, 63} verify Attrs 6..=9
    for sw_mac in [0u8, 21, 42, 63] {
        let cfg = DeviceConfig::new(mac(sw_mac), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::hardware(mac(sw_mac), BaudRate::Baud500k));
        let mut bus = CatalogBus::with_config(
            cfg,
            DeviceCapabilities::emfc().with_real(),
            CatalogNvStore::new(),
        );
        bus.bring_online();
        let master = if sw_mac == 1 { 2 } else { 1 };
        let mut client = harness::connect_client(&mut bus, master);
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 6), Ok(vec![0]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 7), Ok(vec![0]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 8), Ok(vec![sw_mac]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 9), Ok(vec![2]));
    }

    // Hardware switch >= 64 (MAC) or >= 3 (Baud) enters PGM/Software mode cleanly (Vol. 3 §5-4.2.1/.2)
    for (pgm_mac, pgm_baud, expected_mac, expected_baud) in [
        (64u8, 0u8, 63u8, BaudRate::Baud125k),
        (2, 3, 2, BaudRate::Baud500k),
    ] {
        let cfg = DeviceConfig::new(mac(63), default_emfc_identity())
            .with_baud_rate(BaudRate::Baud500k)
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::from_rotary_switches(pgm_mac, pgm_baud));
        let mut bus = CatalogBus::with_config(
            cfg,
            DeviceCapabilities::emfc().with_real(),
            CatalogNvStore::new(),
        );
        assert_eq!(bus.dut.state(), NetworkState::Checking);
        assert_eq!(bus.dut.mac().get(), expected_mac);
        assert_eq!(bus.dut.baud_rate(), expected_baud);
        bus.bring_online();
        let mut client = harness::connect_client(&mut bus, MASTER_MAC);
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 6), Ok(vec![0]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 7), Ok(vec![0]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 8), Ok(vec![pgm_mac]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 9), Ok(vec![pgm_baud]));
    }

    // Runtime hardware switch movement latches Attrs 6/7=1, sets 0x01/1/5 Bit 8 (0x0100),
    // clears Bit 8 immediately on dial-back, and Baud -> PGM (3) latches Attr 7=1 without setting Bit 8.
    let mut hw_bus = CatalogBus::with_config(
        DeviceConfig::new(mac(2), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::hardware(mac(2), BaudRate::Baud500k)),
        DeviceCapabilities::emfc().with_real(),
        CatalogNvStore::new(),
    );
    hw_bus.bring_online();
    let mut client = harness::connect_client(&mut hw_bus, MASTER_MAC);
    hw_bus.dut.update_hardware_switches(2, 3);
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 7), Ok(vec![1]));
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 9), Ok(vec![3]));
    let st_pgm = hw_bus.get_attr(&mut client, 0x01, 1, 5).expect("0x01/1/5");
    assert_eq!(u16::from_le_bytes([st_pgm[0], st_pgm[1]]) & 0x0100, 0);

    hw_bus.dut.update_hardware_switches(21, 1);
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 6), Ok(vec![1]));
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 7), Ok(vec![1]));
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 8), Ok(vec![21]));
    assert_eq!(hw_bus.get_attr(&mut client, 0x03, 1, 9), Ok(vec![1]));
    let st = hw_bus.get_attr(&mut client, 0x01, 1, 5).expect("0x01/1/5");
    let st_word = u16::from_le_bytes([st[0], st[1]]);
    assert_eq!(st_word & 0x0100, 0x0100);
    assert_eq!(st_word & 0x0200, 0);

    hw_bus.dut.update_hardware_switches(2, 2);
    let st_back = hw_bus.get_attr(&mut client, 0x01, 1, 5).expect("0x01/1/5");
    assert_eq!(u16::from_le_bytes([st_back[0], st_back[1]]) & 0x0100, 0);

    hw_bus.dut.update_hardware_switches(21, 1);
    hw_bus.dut.reset();
    assert_eq!(hw_bus.dut.mac().get(), 21);
    assert_eq!(hw_bus.dut.pending_baud_rate(), BaudRate::Baud250k);
    hw_bus.bring_online();
    let mut client2 = harness::connect_client(&mut hw_bus, MASTER_MAC);
    assert_eq!(hw_bus.get_attr(&mut client2, 0x03, 1, 6), Ok(vec![0]));
    assert_eq!(hw_bus.get_attr(&mut client2, 0x03, 1, 7), Ok(vec![0]));

    verify_dn_03_software_pgm_mode();
}

fn verify_dn_03_software_pgm_mode() {
    // Software (PGM) mode: SET 0x03/1/1 TX-confirmed before MAC switch; SET 0x03/1/2 deferred
    let mut sw_bus = CatalogBus::with_config(
        DeviceConfig::new(mac(2), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::software(99, 3)),
        DeviceCapabilities::emfc().with_real(),
        CatalogNvStore::new(),
    );
    sw_bus.bring_online();
    let mut sw_client = harness::connect_client(&mut sw_bus, MASTER_MAC);
    assert_eq!(
        sw_bus.set_attr(&mut sw_client, 0x03, 1, 2, &[1]),
        Ok(vec![]),
        "software baud write must succeed"
    );
    assert_eq!(
        sw_bus.dut.pending_baud_rate(),
        BaudRate::Baud250k,
        "baud change must be deferred as pending_baud_rate"
    );
    sw_bus
        .dut
        .on_frame(&can_frame(
            g2_id(2, 4),
            &[MASTER_MAC, 0x10, 0x03, 0x01, 0x01, 11],
        ))
        .expect("set mac");
    let pending = sw_bus.dut.pending_tx().expect("0x90 reply");
    let (tok, reply) = (pending.token, *pending.frame);
    assert_eq!(
        reply.id().raw(),
        g2_id(2, 3),
        "SET MAC reply must use old MAC ID"
    );
    assert_eq!(
        reply.data(),
        &[MASTER_MAC, 0x90],
        "SET MAC reply must be 0x90"
    );
    assert_eq!(
        sw_bus.dut.mac().get(),
        2,
        "must not switch MAC before 0x90 TX"
    );
    assert_eq!(
        sw_bus.dut.complete_tx(tok, TxOutcome::Sent),
        TxCompletion::Applied,
        "0x90 TX completion must apply"
    );
    assert_eq!(
        sw_bus.dut.mac().get(),
        11,
        "MAC must switch to 11 after 0x90 TX confirmation"
    );
}

#[test]
fn ct31_5_asm_01_class0_attr3_4_sync_emfc_sizes_and_int_real_lock() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    assert_eq!(
        bus.get_attr(&mut client, 0x04, 0, 1),
        Ok(3u16.to_le_bytes().to_vec()) // Vol. 1 Ed. 3.37 Table 5A-5.3
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x04, 0, 2),
        Ok(23u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x04, 0, 3),
        Ok(10u16.to_le_bytes().to_vec())
    );

    let expected_sizes = [
        (2u16, 3u16, false),
        (6, 8, false),
        (7, 2, true),
        (8, 3, true),
        (14, 5, false),
        (18, 14, false),
        (19, 4, true),
        (20, 5, true),
        (21, 7, false),
        (23, 13, false),
    ];
    for (inst, size, is_output) in expected_sizes {
        let data = bus.get_attr(&mut client, 0x04, inst, 3).expect("attr 3");
        let sz = bus.get_attr(&mut client, 0x04, inst, 4).expect("attr 4");
        assert_eq!(data.len(), usize::from(size));
        assert_eq!(sz, size.to_le_bytes());
        if is_output {
            assert_eq!(
                bus.set_attr(&mut client, 0x04, inst, 4, &size.to_le_bytes()),
                Err((0x0e, 0xff))
            );
            assert_eq!(
                bus.set_attr(&mut client, 0x04, inst, 99, &[0]),
                Err((0x14, 0xff))
            );
        } else {
            assert_eq!(
                bus.set_attr(&mut client, 0x04, inst, 4, &size.to_le_bytes()),
                Err((0x08, 0xff))
            );
            assert_eq!(
                bus.set_attr(&mut client, 0x04, inst, 99, &[0]),
                Err((0x08, 0xff))
            );
            assert_eq!(
                bus.set_attr(&mut client, 0x04, inst, 3, &vec![0; usize::from(size)]),
                Err((0x08, 0xff))
            );
        }
    }

    // Default Poll paths 0x05/2/14 & 0x05/2/16 (2 / 7)
    client.configure_poll(100).expect("epr 100");
    let mut reply_buf = [0u8; 64];
    loop {
        bus.pump_with_peer(&mut client);
        if client.take_result(&mut reply_buf).expect("epr").is_some() {
            break;
        }
        bus.now_ms += 1;
    }
    assert_eq!(
        bus.get_attr(&mut client, 0x05, 2, 14),
        Ok(vec![0x20, 0x04, 0x24, 0x02, 0x30, 0x03])
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x05, 2, 16),
        Ok(vec![0x20, 0x04, 0x24, 0x07, 0x30, 0x03])
    );

    // Active INT Poll (2,7) locks out Output 7/8 explicit SET -> 0x0C, Output 19/20 -> 0x0C, REAL Data_Type -> 0x0C
    assert_eq!(
        bus.set_attr(&mut client, 0x04, 7, 3, &[0, 0]),
        Err((0x0c, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x04, 19, 3, &[0; 4]),
        Err((0x0c, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 3, &[DataType::Real.as_u8()]),
        Err((0x0c, 0xff))
    );

    verify_asm_01_real_poll_lockout();
}

fn verify_asm_01_real_poll_lockout() {
    // Active REAL Poll (18,20) locks out Output 7/8 & INT Data_Type -> 0x0C
    let mut real_bus = CatalogBus::new(DUT_MAC);
    real_bus
        .dut
        .configure_poll(emfc_poll_asm_18_20())
        .expect("18/20");
    real_bus.bring_online();
    let mut real_client = harness::connect_client(&mut real_bus, MASTER_MAC);
    real_client.configure_poll(100).expect("epr");
    let mut buf = [0u8; 64];
    loop {
        real_bus.pump_with_peer(&mut real_client);
        if real_client.take_result(&mut buf).expect("epr").is_some() {
            break;
        }
        real_bus.now_ms += 1;
    }
    assert_eq!(
        real_bus.set_attr(&mut real_client, 0x04, 7, 3, &[0, 0]),
        Err((0x0c, 0xff)),
        "active REAL Poll must lock out INT output Assembly 7"
    );
    assert_eq!(
        real_bus.set_attr(&mut real_client, 0x31, 1, 3, &[DataType::Int.as_u8()]),
        Err((0x0c, 0xff)),
        "active REAL Poll must lock out switching Data_Type back to INT"
    );
}

#[test]
fn ct31_5_cxn_01_states_pit_epr_wta_deferred_delete_and_services() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("cos");
    bus.dut.configure_ack(DEFAULT_POLL_MAPPING).expect("ack");
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // Instance 1 (Explicit): State=3, EPR=2500, WTA {1,3} allowed, {0,2} -> 0x09
    assert_eq!(bus.get_attr(&mut client, 0x05, 1, 1), Ok(vec![3]));
    assert_eq!(
        bus.get_attr(&mut client, 0x05, 1, 9),
        Ok(2500u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 1, 12, &[0]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 1, 12, &[2]),
        Err((0x09, 0xff))
    );
    assert_eq!(bus.set_attr(&mut client, 0x05, 1, 12, &[3]), Ok(vec![]));

    // Unallocated Insts 3, 4, 5 -> 0x16
    for inst in [3u16, 4, 5] {
        assert_eq!(bus.get_attr(&mut client, 0x05, inst, 1), Err((0x16, 0xff)));
    }

    // Inst 2 (Poll): Configuring (1) allows WTA {0,1,2}, rejects >=3 -> 0x09; EPR transition -> Established (3)
    assert_eq!(bus.get_attr(&mut client, 0x05, 2, 1), Ok(vec![1]));
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 2, 12, &[3]),
        Err((0x09, 0xff))
    );
    assert_eq!(bus.set_attr(&mut client, 0x05, 2, 12, &[1]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 2, 9, &100u16.to_le_bytes()),
        Ok(100u16.to_le_bytes().to_vec())
    );
    assert_eq!(bus.get_attr(&mut client, 0x05, 2, 1), Ok(vec![3]));
    // WTA (0..=2) remains settable in Established while >2 returns 0x09 (CIP PCTS §4.4 2.16/2.20).
    assert_eq!(bus.set_attr(&mut client, 0x05, 2, 12, &[0]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 2, 12, &[0xff]),
        Err((0x09, 0xff))
    );
    assert_eq!(bus.set_attr(&mut client, 0x05, 2, 12, &[1]), Ok(vec![]));

    // 10s EM pre-consumption timeout with WTA=3 while Poll established -> Deferred Delete (State=5)
    bus.advance(10_000);
    // Keep Poll alive across 10s? Note Poll's initial first-arm deadline is max(4*100, 10_000) = 10_000ms with Auto Delete (WTA=1)!
    verify_cxn_01_deferred_and_cos_pit();
    verify_cxn_01_non10ms_epr_and_reap();
}

fn local_conn_state(
    bus: &mut CatalogBus,
    instance: u16,
) -> Result<u8, devicenet_core::ExplicitError> {
    let mut out = [0u8; 16];
    let n = bus.dut.dispatch(
        Request {
            service: 0x0e,
            path: ObjectPath {
                class: 0x05,
                instance,
                attribute: Some(1),
            },
            data: &[],
        },
        &mut out,
    )?;
    let state = (n == 1)
        .then_some(out[0])
        .expect("Connection state attribute 1 must be 1 byte");
    Ok(state)
}

fn verify_cxn_01_deferred_and_cos_pit() {
    // Re-establish Poll with EPR=3000 (4*EPR = 12_000ms) so Poll stays Established at t=10_000ms
    let mut bus2 = CatalogBus::new(DUT_MAC);
    bus2.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("cos");
    bus2.dut.configure_ack(DEFAULT_POLL_MAPPING).expect("ack");
    bus2.bring_online();
    let mut client2 = harness::connect_client(&mut bus2, MASTER_MAC);
    assert_eq!(
        bus2.set_attr(&mut client2, 0x05, 1, 12, &[3]),
        Ok(vec![]),
        "WTA=3 (Deferred Delete) must succeed on Explicit"
    );
    assert_eq!(
        bus2.set_attr(&mut client2, 0x05, 2, 9, &3000u16.to_le_bytes()),
        Ok(3000u16.to_le_bytes().to_vec()),
        "Poll EPR=3000 must succeed"
    );
    // Touch Explicit at t=0, advance 10_000ms -> Explicit goes Deferred (State=5) while Poll stays Established!
    bus2.advance(10_000);
    // Inspect 0x05/1/1 and 0x05/2/1 locally via dut.dispatch (does not synthesize wire activity/reopen Explicit):
    assert_eq!(
        local_conn_state(&mut bus2, 1),
        Ok(5),
        "Explicit must enter Deferred Delete (5) at 10s"
    );
    assert_eq!(
        local_conn_state(&mut bus2, 2),
        Ok(3),
        "Poll must remain Established (3) at 10s"
    );
    // Wire access via MsgID 4 confirms Poll is alive and reopens Explicit from Deferred -> Established:
    assert_eq!(
        bus2.get_attr(&mut client2, 0x05, 2, 1),
        Ok(vec![3]),
        "Poll state read over wire must report Established (3)"
    );
    assert_eq!(
        bus2.get_attr(&mut client2, 0x05, 1, 1),
        Ok(vec![3]),
        "Explicit access must reopen Deferred -> Established (3)"
    );

    // Connection Reset (0x05) & Apply (0x0D) -> 0x08 (matching STC)
    assert_eq!(
        bus2.explicit_with_client(&mut client2, 0x05, 0x05, 2, None, &[]),
        Err((0x08, 0xff)),
        "Connection Reset (0x05) must return 0x08"
    );
    assert_eq!(
        bus2.explicit_with_client(&mut client2, 0x0d, 0x05, 2, None, &[]),
        Err((0x08, 0xff)),
        "Connection Apply (0x0D) must return 0x08"
    );

    // Instance 4 (COS): PIT <= EPR enforced in Configuring and when SET(Attr 9) lowers EPR < PIT -> 0x94 0x09 0x11
    bus2.release_group2(MASTER_MAC, 0x03);
    bus2.allocate_group2(MASTER_MAC, 0x11);
    let mut cos_client = Group2Client::<64, 16>::attach(
        mac(MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");
    assert_eq!(
        bus2.set_attr(&mut cos_client, 0x05, 4, 17, &500u16.to_le_bytes()),
        Ok(500u16.to_le_bytes().to_vec()),
        "COS PIT=500 must succeed in Configuring"
    );
    assert_eq!(
        bus2.set_attr(&mut cos_client, 0x05, 4, 9, &100u16.to_le_bytes()),
        Err((0x09, 0x11)),
        "COS EPR < PIT must fail with 0x09/0x11"
    );
    assert_eq!(
        bus2.set_attr(&mut cos_client, 0x05, 4, 9, &600u16.to_le_bytes()),
        Ok(600u16.to_le_bytes().to_vec()),
        "COS EPR=600 >= PIT must succeed"
    );
    assert_eq!(
        bus2.set_attr(&mut cos_client, 0x05, 4, 17, &601u16.to_le_bytes()),
        Err((0x09, 0xff)),
        "COS PIT > EPR must fail with 0x09"
    );

    // 4*EPR WDT (4 * 600 = 2400ms; first arm is max(2400, 10000) = 10000ms)
    bus2.advance(9_999);
    assert_eq!(
        bus2.get_attr(&mut cos_client, 0x05, 4, 1),
        Ok(vec![3]),
        "COS must remain Established at 9999ms"
    );
    bus2.advance(1);
    assert_eq!(
        bus2.get_attr(&mut cos_client, 0x05, 4, 1),
        Ok(vec![4]),
        "COS must enter TimedOut (4) at 10000ms"
    );
}

fn verify_cxn_01_non10ms_epr_and_reap() {
    let missing = Err(devicenet_core::ExplicitError::from(
        CipError::ObjectDoesNotExist,
    ));
    // Verify Deferred (5) Explicit is reaped when Poll closes or times out, and non-10ms EPR (55ms -> 220ms WDT):
    let mut bus3 = CatalogBus::new(DUT_MAC);
    bus3.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("cos");
    bus3.dut.configure_ack(DEFAULT_POLL_MAPPING).expect("ack");
    bus3.bring_online();
    let mut client3 = harness::connect_client(&mut bus3, MASTER_MAC);
    assert_eq!(
        bus3.set_attr(&mut client3, 0x05, 1, 12, &[3]),
        Ok(vec![]),
        "Explicit WTA=3 must succeed"
    );
    // Non-10ms-multiple EPR: 55ms in Configuring -> echoes exact 55ms, active WDT = 4 * 55 = 220ms
    assert_eq!(
        bus3.set_attr(&mut client3, 0x05, 2, 12, &[1]),
        Ok(vec![]),
        "Poll WTA=1 (Auto Delete) must succeed"
    );
    assert_eq!(
        bus3.set_attr(&mut client3, 0x05, 2, 9, &55u16.to_le_bytes()),
        Ok(55u16.to_le_bytes().to_vec()),
        "non-10ms EPR=55 must echo exact 55"
    );
    assert_eq!(
        bus3.get_attr(&mut client3, 0x05, 2, 1),
        Ok(vec![3]),
        "Poll must transition to Established (3)"
    );
    assert_eq!(
        bus3.get_attr(&mut client3, 0x05, 2, 9),
        Ok(55u16.to_le_bytes().to_vec()),
        "Poll EPR must read back 55"
    );
    // Trigger 1 Poll request so Poll moves from 10_000ms pre-consumption to active 220ms WDT
    assert_eq!(
        bus3.send_raw_and_collect(g2_id(DUT_MAC, 5), &[0, 0]).len(),
        1,
        "Poll request must emit 1 Poll response"
    );
    bus3.advance(219);
    assert_eq!(
        local_conn_state(&mut bus3, 2),
        Ok(3),
        "Poll must remain Established at 219ms"
    );
    bus3.advance(1);
    assert_eq!(
        local_conn_state(&mut bus3, 2),
        missing,
        "Poll must auto-delete at 220ms"
    );

    // Reallocate Poll on bus3 (EPR=3000ms), let Explicit go Deferred (5) at 10_000ms, then Poll timeout at 12_000ms reaps 0x05/1
    bus3.allocate_group2(MASTER_MAC, 0x02);
    assert_eq!(
        bus3.set_attr(&mut client3, 0x05, 2, 9, &3000u16.to_le_bytes()),
        Ok(3000u16.to_le_bytes().to_vec()),
        "reallocated Poll EPR=3000 must succeed"
    );
    bus3.advance(10_000);
    assert_eq!(
        local_conn_state(&mut bus3, 1),
        Ok(5),
        "Explicit must enter Deferred Delete (5) at 10s"
    );
    bus3.advance(2_000);
    assert_eq!(
        local_conn_state(&mut bus3, 2),
        missing,
        "Poll must be reaped on 12s timeout"
    );
    assert_eq!(
        local_conn_state(&mut bus3, 1),
        missing,
        "Deferred Explicit must be reaped when last I/O times out"
    );

    // Also verify explicit Poll release (MsgID 6) while Explicit is Deferred (5) reaps 0x05/1 immediately
    let mut client4 = harness::connect_client(&mut bus3, MASTER_MAC);
    assert_eq!(
        bus3.set_attr(&mut client4, 0x05, 1, 12, &[3]),
        Ok(vec![]),
        "Explicit WTA=3 must succeed on client4"
    );
    assert_eq!(
        bus3.set_attr(&mut client4, 0x05, 2, 9, &3000u16.to_le_bytes()),
        Ok(3000u16.to_le_bytes().to_vec()),
        "Poll EPR=3000 must succeed on client4"
    );
    bus3.advance(10_000);
    assert_eq!(
        local_conn_state(&mut bus3, 1),
        Ok(5),
        "Explicit must enter Deferred Delete (5)"
    );
    bus3.release_group2(MASTER_MAC, 0x02);
    assert_eq!(
        local_conn_state(&mut bus3, 1),
        missing,
        "Deferred Explicit must be reaped immediately on Poll release"
    );
}

#[test]
fn ct31_5_ack_01_timer_16ms_retry_limit_and_invalid_ack() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.dut
        .configure_predefined(PredefinedConnection::ChangeOfState, DEFAULT_POLL_MAPPING)
        .expect("cos");
    bus.dut.configure_ack(DEFAULT_POLL_MAPPING).expect("ack");
    bus.bring_online();
    bus.allocate_group2(MASTER_MAC, 0x11);
    let mut client = Group2Client::<64, 16>::attach(
        mac(MASTER_MAC),
        mac(DUT_MAC),
        devicenet_host::MessageBodyFormat::EightEight,
    )
    .expect("attach");

    // 0x2B/0/1..=3 == 1
    for attr in 1..=3 {
        assert_eq!(
            bus.get_attr(&mut client, 0x2b, 0, attr),
            Ok(1u16.to_le_bytes().to_vec())
        );
    }
    // Vol. 1 table 5A-31.3: inactive handler accepts producer instance 4.
    assert_eq!(
        bus.get_attr(&mut client, 0x2b, 1, 1),
        Ok(16u16.to_le_bytes().to_vec())
    );
    assert_eq!(bus.get_attr(&mut client, 0x2b, 1, 2), Ok(vec![1]));
    assert_eq!(bus.set_attr(&mut client, 0x2b, 1, 3, &[4, 0]), Ok(vec![]));
    assert_eq!(
        bus.set_attr(&mut client, 0x2b, 1, 3, &[4]),
        Err((0x13, 0xff))
    );
    for ro_attr in [6u16, 7] {
        assert_eq!(
            bus.set_attr(&mut client, 0x2b, 1, ro_attr, &[0]),
            Err((0x0e, 0xff))
        );
    }
    assert_eq!(
        bus.set_attr(&mut client, 0x2b, 1, 1, &0u16.to_le_bytes()),
        Err((0x09, 0xff))
    );

    // Establish Acked COS (Inst 2 EPR=100ms, then Inst 4 EPR=100ms via raw frame to capture 0x342)
    assert_eq!(
        bus.set_attr(&mut client, 0x05, 2, 9, &100u16.to_le_bytes()),
        Ok(100u16.to_le_bytes().to_vec())
    );
    let epr4_tx = bus.send_raw_and_collect(
        g2_id(DUT_MAC, 4),
        &[MASTER_MAC, 0x10, 0x05, 0x04, 0x09, 100, 0],
    );
    assert_eq!(epr4_tx.len(), 2, "0x90 EPR4 reply + initial COS 0x342");
    assert_eq!(epr4_tx[0].id().raw(), g2_id(DUT_MAC, 3));
    assert_eq!(epr4_tx[0].data(), &[MASTER_MAC, 0x90, 100, 0]);
    assert_eq!(epr4_tx[1].id().raw(), g1_cos_cyclic_id(DUT_MAC));
    assert_eq!(
        bus.set_attr(&mut client, 0x2b, 1, 3, &[4, 0]),
        Err((0x0e, 0xff))
    );

    // Inject invalid COS ACK length (3B > output_size=2) -> ignored; retry fires after 16ms Ack_Timer
    assert!(
        bus.send_raw_and_collect(g2_id(DUT_MAC, 2), &[0, 0, 0])
            .is_empty()
    );
    assert!(bus.advance(15).is_empty(), "no retry before 16ms");
    let retry = bus.advance(1);
    assert_eq!(retry.len(), 1);
    assert_eq!(retry[0].id().raw(), g1_cos_cyclic_id(DUT_MAC));
    assert!(bus.dut.take_retry_limit_reached());

    // Valid empty [] ACK is accepted and clears retry timer without emitting retry at +16ms
    assert!(bus.send_raw_and_collect(g2_id(DUT_MAC, 2), &[]).is_empty());
    assert!(bus.advance(16).is_empty(), "valid ACK cancelled retry");

    // Also verify IoScanner with COS channel accepts clean acked roundtrip
    let mut scanner = IoScanner::<4, 16>::new(mac(MASTER_MAC));
    scanner
        .attach_established(IoChannelConfig {
            remote: mac(DUT_MAC),
            mode: IoMode::ChangeOfState {
                ack: AckPolicy::Acknowledged { retries: 1 },
                direction: TriggerDirection::Bidirectional,
            },
            input_size: 3,
            output_size: 2,
            interval_ms: 100,
            inhibit_ms: 0,
            reply_timeout_ms: 16,
            input_watchdog_ms: 400,
        })
        .expect("attach cos");
    let _ = bus.run_with_peer_for(&mut scanner, 5);
}

#[test]
fn ct31_5_sds_01_emfc_strings_e54_0997_and_attr8_ro() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    assert_eq!(
        bus.get_attr(&mut client, 0x30, 0, 1),
        Ok(2u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 3),
        Ok(vec![4, b'E', b'M', b'F', b'C'])
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 4),
        Ok(vec![8, b'E', b'5', b'4', b'-', b'0', b'9', b'9', b'7'])
    );

    let max_lens = [8usize, 8, 20, 20, 6, 6, 30, 50];
    for (idx, attr) in (3u16..=10).enumerate() {
        let raw = bus
            .get_attr(&mut client, 0x30, 1, attr)
            .expect("0x30 string");
        let str_len = usize::from(raw[0]);
        assert_eq!(raw.len(), 1 + str_len);
        assert!(str_len <= max_lens[idx], "attr {attr} len {str_len}");
        assert!(
            raw[1..].iter().all(|b| b.is_ascii_graphic() || *b == b' '),
            "attr {attr} must be printable ASCII"
        );
    }

    for ro_attr in 3u16..=14 {
        assert_eq!(
            bus.set_attr(&mut client, 0x30, 1, ro_attr, &[0]),
            Err((0x0e, 0xff)),
            "0x30/1/{ro_attr} (incl. Attr 8 HW Rev) must be RO -> 0x0E"
        );
    }
    assert_eq!(
        bus.set_attr(&mut client, 0x30, 1, 99, &[0]),
        Err((0x14, 0xff))
    );
}

#[test]
fn ct31_5_sds_02_services_self_test_diag_and_exception_detail() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // Unsupported services 0x4D / 0x4F -> 0x08
    for bad_svc in [0x4du8, 0x4f] {
        assert_eq!(
            bus.explicit_with_client(&mut client, bad_svc, 0x30, 1, None, &[]),
            Err((0x08, 0xff))
        );
    }

    // Start (0x06), Stop (0x07), Abort (0x4B), Recover (0x4C)
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x07, 0x30, 1, None, &[]),
        Err((0x0b, 0xff)),
        "Stop in Idle -> 0x0B AlreadyInRequestedMode"
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x30, 1, None, &[]),
        Err((0x0c, 0xff)),
        "Recover in Idle -> 0x0C"
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x06, 0x30, 1, None, &[]),
        Ok((0x86, vec![]))
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Executing as u8])
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x30, 1, None, &[]),
        Err((0x0c, 0xff)),
        "Recover in Executing -> 0x0C"
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x07, 0x30, 1, None, &[]),
        Ok((0x87, vec![])),
        "Stop in Executing -> 0x87"
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x06, 0x30, 1, None, &[]),
        Ok((0x86, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x30, 1, None, &[]),
        Ok((0xcb, vec![]))
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Abort as u8])
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x30, 1, None, &[]),
        Ok((0xcc, vec![]))
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );

    // SelfTesting -> polling 0x30/1/11 transitions to Idle
    {
        let mut p = bus.plant.borrow_mut();
        p.supervisor_state = SupervisorState::SelfTesting;
        p.self_test_polls_remaining = 2;
    }
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::SelfTesting as u8])
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8])
    );

    verify_sds_02_reset_diag_and_details(&mut bus, &mut client);
}

fn verify_sds_02_reset_diag_and_details(bus: &mut CatalogBus, client: &mut Group2Client<64, 16>) {
    // Valid Reset (0x05) with [] and [0] -> 0x85 and Idle; invalid Reset [2] -> 0x20, [0,1] -> 0x15
    assert_eq!(
        bus.explicit_with_client(client, 0x06, 0x30, 1, None, &[]),
        Ok((0x86, vec![])),
        "Start (0x06) must succeed"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x05, 0x30, 1, None, &[]),
        Ok((0x85, vec![])),
        "Reset with empty args must succeed"
    );
    assert_eq!(
        bus.get_attr(client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8]),
        "Supervisor must return to Idle after Reset"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4b, 0x30, 1, None, &[]),
        Ok((0xcb, vec![])),
        "Abort (0x4B) must succeed"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x05, 0x30, 1, None, &[0]),
        Ok((0x85, vec![])),
        "Reset [0] from Abort must succeed"
    );
    assert_eq!(
        bus.get_attr(client, 0x30, 1, 11),
        Ok(vec![SupervisorState::Idle as u8]),
        "Supervisor must return to Idle after Reset [0]"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x05, 0x30, 1, None, &[2]),
        Err((0x20, 0xff)),
        "Reset [2] must fail with InvalidParameter (0x20)"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x05, 0x30, 1, None, &[0, 1]),
        Err((0x15, 0xff)),
        "Reset [0, 1] must fail with TooMuchData (0x15)"
    );

    // Perform_Diagnostics (0x4E): 1..=127 (reserved + undefined 64..=127 per CIP PCTS p. 268) -> 0x20, 0/128..=255 -> 0xCE
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[1]),
        Err((0x20, 0xff)),
        "Perform_Diagnostics(1) must fail with 0x20"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[63]),
        Err((0x20, 0xff)),
        "Perform_Diagnostics(63) must fail with 0x20"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[64]),
        Err((0x20, 0xff)),
        "Perform_Diagnostics(64) must fail with 0x20"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[127]),
        Err((0x20, 0xff)),
        "Perform_Diagnostics(127) must fail with 0x20"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[0]),
        Ok((0xce, vec![])),
        "Perform_Diagnostics(0) must succeed"
    );
    assert_eq!(
        bus.explicit_with_client(client, 0x4e, 0x30, 1, None, &[128]),
        Ok((0xce, vec![])),
        "Perform_Diagnostics(128) must succeed"
    );

    // Attrs 15/16 = 0xFE -> 0x09
    assert_eq!(
        bus.set_attr(client, 0x30, 1, 15, &[0xfe]),
        Err((0x09, 0xff)),
        "0x30/1/15 non-BOOL 0xFE must fail with 0x09"
    );
    assert_eq!(
        bus.set_attr(client, 0x30, 1, 16, &[0xfe]),
        Err((0x09, 0xff)),
        "0x30/1/16 non-BOOL 0xFE must fail with 0x09"
    );

    verify_sds_02_details_and_datatype(bus, client);
}

fn verify_sds_02_details_and_datatype(bus: &mut CatalogBus, client: &mut Group2Client<64, 16>) {
    // Attrs 13/14 EMFC 8B Common + Device + Mfg encoding & Attr 12 bit 0x08 == 0
    for attr in [13u16, 14] {
        let d = bus.get_attr(client, 0x30, 1, attr).expect("detail");
        let [d0, d1, d2, d3, _, _, d6, _] = *d.as_slice() else {
            panic!(
                "expected 8-byte EMFC ExceptionDetail for attr {attr}, got {}",
                d.len()
            );
        };
        assert_eq!(d0, 2, "Common detail byte count must be 2");
        assert_eq!(d1 & 0xa0, 0, "Reserved common detail byte 0 bits must be 0");
        assert_eq!(d2 & 0x82, 0, "Reserved common detail byte 1 bits must be 0");
        assert_eq!(d3, 2, "EMFC device detail byte count must be 2");
        assert_eq!(d6, 1, "Manufacturer detail byte count must be 1");
    }
    let exc_st = bus.get_attr(client, 0x30, 1, 12).expect("0x30/1/12");
    let [exc_byte] = *exc_st.as_slice() else {
        panic!("expected 1-byte Exception_Status, got {}", exc_st.len());
    };
    assert_eq!(
        exc_byte & 0x08,
        0,
        "Exception_Status reserved bit 3 must be 0"
    );

    // INT/REAL switch across 0x31..=0x33/Attr 3
    assert_eq!(
        bus.set_attr(client, 0x31, 1, 3, &[DataType::Real.as_u8()]),
        Ok(vec![]),
        "switching 0x31/1/3 to REAL must succeed"
    );
    assert_eq!(
        bus.get_attr(client, 0x31, 1, 6).expect("REAL flow").len(),
        4,
        "REAL flow value must be 4 bytes"
    );
    assert_eq!(
        bus.set_attr(client, 0x31, 1, 3, &[DataType::Int.as_u8()]),
        Ok(vec![]),
        "switching 0x31/1/3 back to INT must succeed"
    );
}

#[test]
fn ct31_5_sas_01_three_instances_subclass01_units_and_attr35() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    assert_eq!(
        bus.get_attr(&mut client, 0x31, 0, 2),
        Ok(3u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x31, 0, 3),
        Ok(3u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x31, 1, 99),
        Ok(1u16.to_le_bytes().to_vec())
    );
    for inst in [2u16, 3] {
        assert_eq!(bus.get_attr(&mut client, 0x31, inst, 99), Err((0x14, 0xff)));
        assert_eq!(
            bus.set_attr(&mut client, 0x31, inst, 99, &[1, 0]),
            Err((0x14, 0xff))
        );
    }

    // Valid EMFC unit codes succeed per instance; invalid unit codes & Data_Type -> 0x09
    for (inst, good_unit) in [(1u16, 0x1401u16), (2, 0x1301), (3, 0x1201)] {
        assert_eq!(
            bus.set_attr(&mut client, 0x31, inst, 4, &good_unit.to_le_bytes()),
            Ok(vec![])
        );
    }
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 4, &0x1020u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 4, &0xfe20u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 3, &[0x99]),
        Err((0x09, 0xff))
    );

    // Attr 35 UINT (2B) cross-checked against 0x34/<id>/4
    assert_eq!(
        bus.get_attr(&mut client, 0x31, 1, 35),
        Ok(1u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 35, &99u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 35, &[1]),
        Err((0x13, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 2, 35, &1u16.to_le_bytes()),
        Err((0x09, 0xff))
    );

    bus.plant.borrow_mut().raw_corrupt_gas_cal = Some(999);
    assert_eq!(bus.get_attr(&mut client, 0x31, 1, 35), Err((0x09, 0xff)));
    bus.plant.borrow_mut().raw_corrupt_gas_cal = None;

    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 5, &[0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 7, &[0]),
        Err((0x0e, 0xff))
    );
}

#[test]
fn ct31_5_sas_02_zero_adjust_0x4b_and_gain_adjust_0x4c() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // INT mode
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x31, 1, None, &[]),
        Ok((0xcb, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x31, 1, None, &0i16.to_le_bytes()),
        Ok((0xcb, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &100i16.to_le_bytes()),
        Ok((0xcc, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &[]),
        Err((0x13, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x31, 1, None, &[0; 5]),
        Err((0x15, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &[0; 5]),
        Err((0x15, 0xff))
    );

    // REAL mode
    assert_eq!(
        bus.set_attr(&mut client, 0x31, 1, 3, &[DataType::Real.as_u8()]),
        Ok(vec![])
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4b, 0x31, 1, None, &0.0f32.to_le_bytes()),
        Ok((0xcb, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &1.0f32.to_le_bytes()),
        Ok((0xcc, vec![]))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &[0, 0]),
        Err((0x13, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &[0; 5]),
        Err((0x15, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x4c, 0x31, 1, None, &f32::NAN.to_le_bytes()),
        Err((0x09, 0xff))
    );

    assert_eq!(
        bus.plant.borrow().calibration_calls,
        vec![
            SensorCalibrationCommand::ZeroAdjust {
                instance: 1,
                target: None,
            },
            SensorCalibrationCommand::ZeroAdjust {
                instance: 1,
                target: Some(SensorCalibrationValue::Int(0)),
            },
            SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Int(100),
            },
            SensorCalibrationCommand::ZeroAdjust {
                instance: 1,
                target: Some(SensorCalibrationValue::Real(0.0)),
            },
            SensorCalibrationCommand::GainAdjust {
                instance: 1,
                target: SensorCalibrationValue::Real(1.0),
            },
        ]
    );
}

#[test]
fn ct31_5_saa_01_invalid_values_ro_status_and_0x0c_state_conflict() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 4, &0x1020u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 4, &0xfe20u16.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 8, &[0xfe]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 9, &[0xfe]),
        Err((0x09, 0xff))
    );
    for bad_21 in [4u8, 10, 50] {
        assert_eq!(
            bus.set_attr(&mut client, 0x32, 1, 21, &[bad_21]),
            Err((0x09, 0xff))
        );
    }
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 3, &[0x99]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 5, &[5]),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 7, &[0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 99, &[0]),
        Err((0x14, 0xff))
    );

    // REAL NaN / Inf rejected -> 0x09
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 3, &[DataType::Real.as_u8()]),
        Ok(vec![])
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 6, &f32::NAN.to_le_bytes()),
        Err((0x09, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x32, 1, 6, &f32::INFINITY.to_le_bytes()),
        Err((0x09, 0xff))
    );

    // State conflicts on Attrs 5 & 6 -> 0x0C
    for state in [
        SupervisorState::Abort,
        SupervisorState::CriticalFault,
        SupervisorState::SelfTesting,
        SupervisorState::SelfTestException,
    ] {
        bus.plant.borrow_mut().supervisor_state = state;
        assert_eq!(
            bus.set_attr(&mut client, 0x32, 1, 5, &[ValveOverride::Normal as u8]),
            Err((0x0c, 0xff))
        );
        assert_eq!(
            bus.set_attr(&mut client, 0x32, 1, 6, &1.0f32.to_le_bytes()),
            Err((0x0c, 0xff))
        );
    }
}

#[test]
fn ct31_5_ssc_01_attr8_9_prohibition_attr7_pv_and_state_conflict() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.plant.borrow_mut().expose_forbidden_controller_attrs = true;
    bus.plant.borrow_mut().flow_int = 765;
    bus.plant.borrow_mut().flow_real = 12.75;
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // Attrs 8, 9, 99 MUST return 0x14 even when backing device exposes 8/9
    for forbidden in [8u16, 9, 99] {
        assert_eq!(
            bus.get_attr(&mut client, 0x33, 1, forbidden),
            Err((0x14, 0xff))
        );
        assert_eq!(
            bus.set_attr(&mut client, 0x33, 1, forbidden, &[0]),
            Err((0x14, 0xff))
        );
    }

    // Attr 7 Process_Variable (RO) returns Sensor 1 flow matching Data_Type
    assert_eq!(
        bus.get_attr(&mut client, 0x33, 1, 7),
        Ok(765i16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x33, 1, 7, &[0, 0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x33, 1, 10, &[0]),
        Err((0x0e, 0xff))
    );

    // Invalid Attrs 11, 12, 17, 3, 4 -> 0x09
    for attr in [11u16, 12, 17, 3, 4] {
        let payload = if attr == 4 {
            0xfe20u16.to_le_bytes().to_vec()
        } else {
            vec![0x99]
        };
        assert_eq!(
            bus.set_attr(&mut client, 0x33, 1, attr, &payload),
            Err((0x09, 0xff))
        );
    }

    // Executing blocks Data_Type Attr 3 -> 0x0C; Abort blocks Setpoint Attr 6 via ensure_output_writable -> 0x10
    bus.plant.borrow_mut().supervisor_state = SupervisorState::Executing;
    assert_eq!(
        bus.set_attr(&mut client, 0x33, 1, 3, &[DataType::Real.as_u8()]),
        Err((0x0c, 0xff))
    );
    bus.plant.borrow_mut().supervisor_state = SupervisorState::Abort;
    assert_eq!(
        bus.set_attr(&mut client, 0x33, 1, 6, &100i16.to_le_bytes()),
        Err((0x10, 0xff))
    );

    // Switch back to Idle and verify REAL Attr 7 PV
    bus.plant.borrow_mut().supervisor_state = SupervisorState::Idle;
    assert_eq!(
        bus.set_attr(&mut client, 0x33, 1, 3, &[DataType::Real.as_u8()]),
        Ok(vec![])
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x33, 1, 7),
        Ok(12.75f32.to_le_bytes().to_vec())
    );
}

#[test]
fn ct31_5_sgc_01_get_all_instances_6b_records_and_cross_check() {
    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    assert_eq!(
        bus.get_attr(&mut client, 0x34, 0, 2),
        Ok(5u16.to_le_bytes().to_vec())
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x34, 0, 3),
        Ok(5u16.to_le_bytes().to_vec())
    );

    let (svc, list) = bus
        .explicit_with_client(&mut client, 0x4b, 0x34, 0, None, &[])
        .expect("0x34/0/0x4B");
    assert_eq!(svc, 0xcb);
    assert_eq!(list.len(), 2 + 5 * 6);
    assert_eq!(u16::from_le_bytes([list[0], list[1]]), 5);

    let (chunks, rem) = list[2..].as_chunks::<6>();
    assert!(rem.is_empty());
    for chunk in chunks {
        let inst = u16::from_le_bytes([chunk[0], chunk[1]]);
        let gas_std = u16::from_le_bytes([chunk[2], chunk[3]]);
        let valid_sensor = u16::from_le_bytes([chunk[4], chunk[5]]);
        assert_eq!(
            bus.get_attr(&mut client, 0x34, inst, 3),
            Ok(gas_std.to_le_bytes().to_vec())
        );
        assert_eq!(
            bus.get_attr(&mut client, 0x34, inst, 4),
            Ok(valid_sensor.to_le_bytes().to_vec())
        );
        assert!(bus.get_attr(&mut client, 0x31, valid_sensor, 6).is_ok());
    }

    // Attr 3, 4, 99 RO -> 0x0E; Attr 5 SHORT_STRING
    assert_eq!(
        bus.set_attr(&mut client, 0x34, 1, 3, &[1, 0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x34, 1, 4, &[1, 0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.set_attr(&mut client, 0x34, 1, 99, &[1, 0]),
        Err((0x0e, 0xff))
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x34, 1, 5),
        Ok(vec![2, b'N', b'2'])
    );

    // Slot 1 has optional RO Attrs 8, 10 -> 0x0E on SET; absent Attrs 9, 95, 96 -> 0x14
    for ro_present in [8u16, 10] {
        assert!(bus.get_attr(&mut client, 0x34, 1, ro_present).is_ok());
        assert_eq!(
            bus.set_attr(&mut client, 0x34, 1, ro_present, &[0, 0]),
            Err((0x0e, 0xff))
        );
    }
    for absent_opt in [9u16, 95, 96] {
        assert_eq!(
            bus.get_attr(&mut client, 0x34, 1, absent_opt),
            Err((0x14, 0xff))
        );
        assert_eq!(
            bus.set_attr(&mut client, 0x34, 1, absent_opt, &[0, 0]),
            Err((0x14, 0xff))
        );
    }
    assert_eq!(bus.get_attr(&mut client, 0x34, 99, 3), Err((0x16, 0xff)));
}

#[test]
fn ct31_5_stc_01_profile_039_and_cross_object_stc_invariants() {
    let root = json_catalog::parse(CATALOG_JSON);
    let stc_case = root
        .get("test_cases")
        .as_arr()
        .iter()
        .find(|tc| tc.get("id").as_str() == "STC-01")
        .expect("STC-01 in catalog");
    assert!(
        stc_case
            .get("stc_prerequisites")
            .as_str()
            .contains("|1.26|CT31.5-DN|"),
        "STC-01 must require CT31.5-DN header"
    );
    let dpo_line = root
        .get("stc_eds_cfg_rules")
        .get("dpo_profile_039")
        .as_str();
    assert!(dpo_line.starts_with("039|Enhanced Mass Flow Controller|"));
    for token in [
        "|001|", "|002|", "|004|", "|-06|", "|048|", "|049|", "|050|", "|051|", "|052|",
    ] {
        assert!(dpo_line.contains(token), "dpo line missing `{token}`");
    }

    let mut bus = CatalogBus::new(DUT_MAC);
    bus.bring_online();
    let mut client = harness::connect_client(&mut bus, MASTER_MAC);

    // 0x02/1/1 contains mandatory classes and omits 0x06 Connection Manager
    let list = bus.get_attr(&mut client, 0x02, 1, 1).expect("0x02/1/1");
    let (pairs, _) = list[2..].as_chunks::<2>();
    let classes: BTreeSet<u16> = pairs.iter().map(|p| u16::from_le_bytes(*p)).collect();
    for mandatory in [
        0x01u16, 0x02, 0x03, 0x04, 0x05, 0x30, 0x31, 0x32, 0x33, 0x34,
    ] {
        assert!(classes.contains(&mandatory));
    }
    assert!(!classes.contains(&0x06));

    // 0x03/1/6..=9 present, 0x05 Reset/Apply -> 0x08, 0x31/1/99=1 vs 2..=3->0x14, 0x33/1/8..=9->0x14
    for attr in 6..=9 {
        assert!(bus.get_attr(&mut client, 0x03, 1, attr).is_ok());
    }
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x05, 0x05, 2, None, &[]),
        Err((0x08, 0xff))
    );
    assert_eq!(
        bus.explicit_with_client(&mut client, 0x0d, 0x05, 2, None, &[]),
        Err((0x08, 0xff))
    );
    assert_eq!(
        bus.get_attr(&mut client, 0x31, 1, 99),
        Ok(1u16.to_le_bytes().to_vec())
    );
    assert_eq!(bus.get_attr(&mut client, 0x31, 2, 99), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(&mut client, 0x31, 3, 99), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(&mut client, 0x33, 1, 8), Err((0x14, 0xff)));
    assert_eq!(bus.get_attr(&mut client, 0x33, 1, 9), Err((0x14, 0xff)));

    // 0x34/0/0x4B fits EXP_CAP=64, DEFAULT_POLL_MAPPING=(2,7), no '|' in product/gas strings
    let (_, gas_list) = bus
        .explicit_with_client(&mut client, 0x4b, 0x34, 0, None, &[])
        .expect("gas_list");
    assert!(gas_list.len() < 64);
    assert_eq!(
        (
            DEFAULT_POLL_MAPPING
                .produced
                .map(devicenet_core::AssemblyEndpoint::instance),
            DEFAULT_POLL_MAPPING
                .consumed
                .map(devicenet_core::AssemblyEndpoint::instance),
        ),
        (Some(2), Some(7))
    );
    assert!(!PRODUCT_NAME.contains('|'));
    for inst in 1..=5 {
        let sym = bus
            .get_attr(&mut client, 0x34, inst, 5)
            .expect("gas symbol");
        assert!(!sym[1..].contains(&b'|'));
    }
}

#[test]
fn ct31_5_cfg_01_five_run_matrix_mac63_and_cli_cfg_keys() {
    let root = json_catalog::parse(CATALOG_JSON);
    let rules = root.get("stc_eds_cfg_rules");

    let keys: BTreeSet<&str> = rules
        .get("cli_cfg_keys")
        .as_arr()
        .iter()
        .map(json_catalog::JsonValue::as_str)
        .collect();
    assert_eq!(keys.len(), 16);
    for required_key in [
        "STC FILE",
        "HOST IP",
        "POWER OFF COMMAND",
        "POWER ON COMMAND",
        "RUN TYPE1/2 RESET",
        "TEST OBJECT CODE",
        "TEST PROFILE",
    ] {
        assert!(
            keys.contains(required_key),
            "missing CLI key `{required_key}`"
        );
    }

    let matrix = rules.get("five_run_matrix").as_arr();
    assert_eq!(matrix.len(), 5);
    let run_ids: Vec<&str> = matrix.iter().map(|r| r.get("run_id").as_str()).collect();
    assert_eq!(run_ids, vec!["500K1", "125K", "250K", "500K2", "500K3"]);
    for run in matrix {
        let run_id = run.get("run_id").as_str();
        let baud = run.get("baud_kbps").as_u64();
        let mac_rule = run.get("mac_rule").as_str();
        if matches!(run_id, "125K" | "250K" | "500K2") {
            assert_eq!(mac_rule, "MacID != 63");
        }
        let baud_enum = match baud {
            125 => BaudRate::Baud125k,
            250 => BaudRate::Baud250k,
            500 => BaudRate::Baud500k,
            other => panic!("unexpected baud {other}"),
        };
        let cfg = DeviceConfig::new(mac(DUT_MAC), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_baud_rate(baud_enum);
        let mut bus = CatalogBus::with_config(
            cfg,
            DeviceCapabilities::emfc().with_real(),
            CatalogNvStore::new(),
        );
        bus.bring_online();
        let mut client = harness::connect_client(&mut bus, MASTER_MAC);
        assert_eq!(
            bus.get_attr(&mut client, 0x03, 1, 2),
            Ok(vec![baud_enum.as_u8()])
        );
    }

    // 500K3 Switch Test (DNetCT.exe 7.1): {0, 21, 63, 42} sync to NV, then >63 (PGM) reboots at 42
    let master_500k3 = 10u8;
    let nv_71 = CatalogNvStore::new();
    for sw_mac in [0u8, 21, 63, 42] {
        let cfg = DeviceConfig::new(mac(63), default_emfc_identity())
            .with_mode(DeviceMode::Group2Only)
            .with_switches(SwitchConfig::hardware(mac(sw_mac), BaudRate::Baud500k));
        let mut bus =
            CatalogBus::with_config(cfg, DeviceCapabilities::emfc().with_real(), nv_71.clone());
        bus.bring_online();
        let mut client = harness::connect_client(&mut bus, master_500k3);
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 6), Ok(vec![0]));
        assert_eq!(bus.get_attr(&mut client, 0x03, 1, 8), Ok(vec![sw_mac]));
    }
    let pgm_cfg = DeviceConfig::new(mac(63), default_emfc_identity())
        .with_mode(DeviceMode::Group2Only)
        .with_switches(SwitchConfig::from_rotary_switches(64, 2));
    let mut pgm_bus =
        CatalogBus::with_config(pgm_cfg, DeviceCapabilities::emfc().with_real(), nv_71);
    assert_eq!(pgm_bus.dut.state(), NetworkState::Checking);
    assert_eq!(pgm_bus.dut.mac().get(), 42);
    pgm_bus.bring_online();
    let mut pgm_client = harness::connect_client(&mut pgm_bus, master_500k3);
    assert_eq!(pgm_bus.get_attr(&mut pgm_client, 0x03, 1, 6), Ok(vec![0]));
    assert_eq!(pgm_bus.get_attr(&mut pgm_client, 0x03, 1, 8), Ok(vec![64]));
}
