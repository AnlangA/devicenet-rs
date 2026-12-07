# cip-semiconductor-objects

`#![no_std]` and `#![forbid(unsafe_code)]` implementation of the CIP Semiconductor Flow Controller profiles (CIP Vol. 1 Ed. 3.37 §6-29 MFC, §6-39 EMFC, §5A-5 Assembly, and §5A-35..§5A-39 S-Series Objects) with zero heap allocation.

## Architecture

- **`SemiconductorDevice`** (`src/lib.rs`): Device trait providing:
  - identity: `product_name()`
  - atomic fallible `INT` / optional `REAL` process snapshots (`ProcessInputs<T>`) and typed output commands (`OutputCommand<T>`): `int_inputs()`, `apply_int_outputs()`, `real_inputs()`, `apply_real_outputs()`
  - standard S-series attribute hooks and zero-heap gas calibration enumeration: `read_standard()`, `write_standard()`, `visit_gas_calibrations()`
  - supervisor, calibration, and reset hooks: `supervisor_state()`, `supervisor_event()`, `supervisor_command()`, `calibrate_sensor()`, `reset_application(ResetKind)`
  - optional validated vendor-specific Assembly (`0x04`, `100..=199`) hooks: `vendor_assemblies()`, `read_vendor_assembly()`, `write_vendor_assembly()`
- **`DeviceCapabilities`** (`src/lib.rs`): Static capability bitflags (`ACTUATOR`, `REAL`, `GAS_CALIBRATION`, `EXTENDED_EXCEPTION`) locked immutably at [`FlowControllerProfile::new`] construction.
- **`FlowControllerProfile<D, const SENSORS: u16>`** (`src/profile.rs`): Shared `ObjectDictionary`, `IoAssemblyMap`, and `RoutedDictionary` implementation (`SENSORS = 1` for MFC, `SENSORS = 3` for EMFC) handling:
  - Assembly Object (`0x04`): Class `0` attributes (`1` Revision=`2`, `2` Max Instance, `3` Num Instances with vendor deduplication), Instance attributes `3` (`Data`) and `4` (`Size`), standard Poll/Predefined bindings (`2`, `6`, `7`, `8`, `14`, `18`, `19`, `20`, `21`, `23`), validated vendor assemblies (`100..=199`), and active standard I/O `INT`/`REAL` mutual exclusion (pure-vendor I/O connections never mutate or lock `Data_Type`).
  - S-Series Objects (`0x30..=0x34`): Class `0` attributes (`1` Revision, `2` Max Instance, `3` Num Instances, optional `99` Subclass), Supervisor explicit services (`0x05`, `0x06`, `0x07`, `0x4B`, `0x4C`, `0x4E` including `Perform_Diagnostics` ID validation), Sensor calibration (`0x4B` `Zero_Adjust`, `0x4C` `Gain_Adjust`), streaming `Get_All_Instances` (`0x34/0` service `0x4B`), typed enum/bool validation across `0x30..=0x34`, and Sensor attribute `35` cross-validation.
- **`protocol`** (`src/protocol.rs`): Canonical CIP Semiconductor S-series constants, enums (`SemiClassId`, `SupervisorService`, `SensorSafeState`, `ActuatorSafeState`, `ControllerControlMode`, `ControllerSafeState`, etc.), and bitflag newtypes (`CommonException0`, `CommonException1`, `SensorStatus`, `ActuatorStatus`, `ControllerStatus`).
- **`host-codec` feature**: Exposes host/scanner-side `INT`/`REAL` Assembly encoders and decoders (`decode_int_input_assembly`, `encode_int_output_assembly`, `decode_real_input_assembly`, `encode_real_output_assembly`).

## Object & Capability Matrix

| Class | Object | Condition | Class `0` Rev / Max / Num / Subclass | Key Attributes & Services |
| --- | --- | --- | --- | --- |
| `0x04` | Assembly | Always | `2` / dynamic (`7..=23`, or up to `199` with vendor assemblies) / dynamic (`2..=10` + distinct vendor) / — | Attr `3` (`Data`), Attr `4` (`Size` `UINT`); standard `{2, 6, 7, 8, 14, 18, 19, 20, 21, 23}` + vendor `100..=199` |
| `0x30` | S-Device Supervisor | Always | `2` / `1` / `1` / optional `99` | Attr `3..=11`, coherent `12` (`Exception_Status`), gated `13..=14`, `15..=16`; services `0x05` (`Reset`), `0x06` (`Start`), `0x07` (`Stop`), `0x4B` (`Abort`), `0x4C` (`Recover`), `0x4E` (`Perform_Diagnostics`) |
| `0x31` | S-Analog Sensor | Always | `1` / `SENSORS` / `SENSORS` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `6` (`Value`), `8..=9`, `25` (`Safe_State`), gated `35` (`Active_Gas_Calibration_Instance`), inst `1` attr `99 = 1`; services `0x4B` (`Zero_Adjust`), `0x4C` (`Gain_Adjust`) |
| `0x32` | S-Analog Actuator | `caps.actuator` | `1` / `1` / `1` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `5` (`Override`), `6` (`Value`), `7` (`Status`), `8..=9`, `21` (`Safe_State`) |
| `0x33` | S-Single-Stage Controller | Always | `1` / `1` / `1` / optional `99` | Attr `3` (`Data_Type`), `4` (`Data_Units`), `5` (`Control_Mode`), `6` (`Setpoint`), EMFC `7` (`Process_Variable`), `10` (`Status`), `11..=12`, `17` (`Safe_State`) |
| `0x34` | S-Gas Calibration | `caps.gas_calibration` | `1` / dynamic (default `1`) / dynamic (default `1`) / optional `99` | Class service `0x4B` (`Get_All_Instances`), Attr `3` (`Gas_Standard_Number`), `4` (`Valid_Sensor_Instance`, `1..=SENSORS`), `5..=10`, `95..=96`, `99` (`Subclass = 1`) |

## Verification

```powershell
cargo fmt -p cip-semiconductor-objects -- --check
cargo clippy -p cip-semiconductor-objects --all-targets --all-features -- -D warnings
cargo clippy -p cip-semiconductor-objects --all-targets --no-default-features -- -D warnings
cargo test -p cip-semiconductor-objects --all-features
cargo test -p cip-semiconductor-objects --no-default-features
cargo check -p cip-semiconductor-objects --no-default-features --target thumbv7em-none-eabihf
$env:RUSTDOCFLAGS = "-D warnings"; cargo doc -p cip-semiconductor-objects --no-deps --all-features
```
