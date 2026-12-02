# cip-semiconductor-objects

`#![no_std]` and `#![forbid(unsafe_code)]` implementation of the CIP Semiconductor Flow Controller profiles (CIP Vol. 1 Ed. 3.37 §6-29 MFC, §6-39 EMFC, §5A-5 Assembly, and §5A-35..§5A-39 S-Series Objects) with zero heap allocation.

## Architecture

- **`SemiconductorDevice`** (`src/lib.rs`): Clean 12-method device trait providing `capabilities()`, `product_name()`, atomic `int_inputs()` / `apply_int_outputs()`, optional `real_inputs()` / `apply_real_outputs()`, `read_standard()` / `write_standard()`, and `supervisor_*` / `reset_application(ResetKind)` hooks.
- **`DeviceCapabilities`** (`src/lib.rs`): Declares optional capabilities (`actuator`, `real`, `gas_calibration`, `extended_exception`) used dynamically across Assembly `0x04` and S-Series `0x30..=0x34`.
- **`FlowControllerProfile<D, const SENSORS: u16>`** (`src/profile.rs`): Shared `ObjectDictionary` and `RoutedDictionary` implementation (`SENSORS = 1` for MFC, `SENSORS = 3` for EMFC) handling:
  - Assembly Object (`0x04`): Class `0` attributes (`1` Revision=`2`, `2` Max Instance, `3` Num Instances), Instance attribute `3` (`Data`) and `4` (`Size`), Poll/Predefined binding (`2`/`6`/`7`/`8`/`14`/`18`/`19`/`20`/`21`/`23`), and INT/REAL mutual exclusion.
  - S-Series Objects (`0x30..=0x34`): Class `0` attributes (`1` Revision, `2` Max Instance, `3` Num Instances, `99` Subclass), Supervisor explicit services (`0x05`, `0x4B..=0x4F` including `Perform_Diagnostics` ID validation), `Gas_List` (`0x34/0` service `0x4B`), and `Sensor` attr `35` cross-validation.
- **`NumericState`** (`src/numeric.rs`): Owns per-instance `Data_Type` (`0xC3` INT default / `0xCA` REAL) with optional NV persistence fallback, coherent `Exception_Status` (`0x30/1/12`), and `ResetKind::PowerCycle` vs `ResetKind::RestoreDefaults` semantics.

## Object & Capability Matrix

| Class | Object | Condition | Class `0` Rev / Max / Num / Subclass | Key Attributes & Services |
| --- | --- | --- | --- | --- |
| `0x04` | Assembly | Always | `2` / dynamic (`7..=23`) / dynamic (`2..=10`) / — | Attr `3` (`Data`), Attr `4` (`Size` UINT) |
| `0x30` | S-Device Supervisor | Always | `2` / `1` / `1` / `0` | Attr `3..=11`, coherent `12` (`Exception_Status`), gated `13..=14`, services `0x05`, `0x4B..=0x4F` |
| `0x31` | S-Analog Sensor | Always | `1` / `SENSORS` / `SENSORS` / `0` | Attr `3` (`Data_Type`), `6` (`Value`), gated `35`, inst `1` attr `99 = 1` |
| `0x32` | S-Analog Actuator | `caps.actuator` | `1` / `1` / `1` / `0` | Attr `3` (`Data_Type`), `5` (`Override`), `6` (`Value`) |
| `0x33` | S-Single Stage Controller | Always | `1` / `1` / `1` / `0` | Attr `3` (`Data_Type`), `6` (`Setpoint`) |
| `0x34` | S-Gas Calibration | `caps.gas_calibration` | `1` / `1` / `1` / `0` | Class service `0x4B` (`Gas_List`), Attr `3` (`1..=SENSORS`) |

## Verification

```powershell
cargo check -p cip-semiconductor-objects --no-default-features --target thumbv7em-none-eabihf --locked
cargo test -p cip-semiconductor-objects --lib --all-features --locked
cargo clippy -p cip-semiconductor-objects --lib --all-features --locked -- -D warnings
```
