# `devicenet-rs` Production Redesign & Architecture Specification

> **Protocol Baselines:** CIP Vol. 1 Ed. 3.37 (with CT31.4-DN Vol. 1 Ed. 3.38 deltas tracked), DeviceNet Vol. 3 Ed. 1.16, CIP PCTS PUB00166R27, DeviceNet PCTS PUB00167 Rev. CT-31.  
> **C11 ABI Version:** `DN_ABI_VERSION = 2`  
> **Safety & Runtime Guarantees:** `#![no_std]`, zero heap allocation, compile-time static capacities, `#![forbid(unsafe_code)]` across all 6 Rust library crates, `#![deny(unsafe_op_in_unsafe_fn)]` in `devicenet-ffi`.

---

## 1. Executive Summary & Redesign Goals

`devicenet-rs` is a pure-Rust, `no_std`, zero-heap DeviceNet protocol stack targeting both bare-metal microcontrollers (such as ARM Cortex-M4F `thumbv7em-none-eabihf`) and industrial PC hosts (`x86_64-pc-windows-msvc` / Linux). The redesign addresses architectural coupling, C11 ABI fragmentation, memory bloat, and CIP/DeviceNet conformance gaps identified in the initial prototype while preserving the full capability scope defined in [plan.md](../plan.md) and [AGENTS.md](../AGENTS.md):

1. **Strict `no_std` & Zero Heap Allocation:** No `alloc`, `std`, `malloc`, or dynamic containers in any production crate or C11 FFI layer. All message buffers, I/O images, connection tables, scan lists, and proxy sessions are statically sized via Rust `const` generics and caller-owned C storage buffers.
2. **Synchronous, Non-Blocking Execution:** Every node (`Device`, `MfcDevice`, `EmfcDevice`, `HostPing`, `Group2Admission`, `Group2Client`, `UcmmClient`, `Group2Proxy`, `Scanner`) implements `devicenet_core::Node` (and `TaggedNode` where transmission invalidation tokens apply), driven deterministically by monotonic millisecond clocks (`on_time`, `next_deadline`), received CAN frames (`on_frame` returning `Result<(), ReceiveBusy>`), and driver TX completions (`pending_transmission` / `complete_transmission`).
3. **Elimination of `unsafe` Intrusive Pointers & Trait/Profile Duplication:**
   - All 6 Rust library crates enforce `#![forbid(unsafe_code)]`.
   - `cip-semiconductor-objects` replaces the bloated 15-method `ProcessData` trait with `SemiconductorDevice` and `FlowControllerProfile<D, SENSORS>`, eliminating ~80% code duplication between `devicenet-mfc` and `devicenet-emfc`.
   - `devicenet-device` unifies `Device`, `PredefinedSet<IO_CAP>`, and per-port `ExplicitFragmentEngine<EXP_CAP>` instances, removing the external `FragmentedDevice` and `PredefinedWorkspace` wrappers.
   - `devicenet-ffi` (`DN_ABI_VERSION = 2`) replaces the 4 split C storage buffers, unsafe intrusive `NonNull` linked list (`FfiWorkspaces`), and v1/v2/v3 profile proliferation with a single `dn_device_storage_t`, value-copied callback tables, and 3 consolidated headers.
4. **Production Conformance & Data Consistency:**
   - Complete mandatory CIP/DeviceNet base objects (`0x01`, `0x02`, `0x03`, `0x04`, `0x05`, `0x2B`) and S-series class attributes (`0x30..=0x34`).
   - Dual independent explicit fragmentation ports (`Instance 1` Predefined + `Instance 6` UCMM Dynamic) with zero cross-port starvation.
   - Atomic process-data snapshots across multi-frame input Assemblies, validated output Assembly commits, and Supervisor state gating.
   - Coherent `NumericState` (`Data_Type` `0xC3` / `0xCA`, optional NV persistence, `Exception_Status` `0x30/1/12`, and `ResetKind::PowerCycle` vs `ResetKind::RestoreDefaults`).
   - Compact `Scanner` memory footprint (`<= 8.5 KiB` on 64-bit targets, fitting inside `DN_SCANNER_STORAGE_BYTES = 10240u`) suitable for MCU deployment.

---

## 2. Current-State Audit & Gap Matrix

### 2.1 Comparison Against `plan.md` Goals

| `plan.md` Requirement | Pre-Redesign State | Redesign Resolution |
| --- | --- | --- |
| **§1 C Data R/W Contract (`read_inputs` / `apply_outputs`, snapshot anti-tearing, atomic validation, instance isolation)** | Proliferated v1/v2/v3 traits (`ProcessData`) and C callback tables (`dn_mfc_callbacks[_v2/_v3]_t`). `Device` required 4 separate C storage buffers bound via an `unsafe` raw-pointer linked list (`FfiWorkspaces`). | Unified `SemiconductorDevice` trait in Rust and single canonical `dn_mfc_callbacks_t` / `dn_emfc_callbacks_t` in `devicenet_profiles.h`, copied by value alongside `void *ctx` into a single `dn_device_storage_t`. Zero global mutable state. |
| **§2 Crate Boundaries (`core` -> `device` / `semiconductor` / `host` -> `mfc` / `emfc` -> `ffi`)** | `devicenet-mfc` and `devicenet-emfc` duplicated ~80% of Assembly and S-series routing. `devicenet-core` lacked symmetric explicit path encoding and padded EPATH encoding, causing duplication in `device` and `host`. | Acyclic DAG enforced. `MessageBodyFormat` + `encode_padded_epath` moved to `devicenet-core::message_group`. Shared `FlowControllerProfile<D, SENSORS>` extracted into `cip-semiconductor-objects`. |
| **§3 Communication & Runtime Model (`no_std`, static capacities, Group 2 Only, UCMM, 5 I/O modes, fragmentation)** | `Device` lacked built-in explicit fragmentation (`FragmentedDevice` wrapper) and could not combine UCMM + Predefined without external `PredefinedWorkspace`. `MAX_POLL_DATA = 16` and `COS_SAMPLE_MS = 1` were hardcoded. `Group2Client` / `UcmmClient` were single-frame only (`<= 8` bytes). | `Device<D, S, EXP_CAP, IO_CAP>` embeds `PredefinedSet<IO_CAP>` and dual `ExplicitFragmentEngine<EXP_CAP>` ports natively; `cos_sample_period_ms` is configurable (`0` disables periodic polling); `Group2Client<EXP_CAP, IO_CAP>` and `UcmmClient<EXP_CAP>` include `ExplicitExchange<EXP_CAP>` and `IoFragmenter`/`IoReassembly`. |
| **§4 Implementation & Acceptance (Cortex-M static ELF link, zero-heap audit, Rust & C regression)** | `thumbv6m-none-eabi` build scripts existed, but no Cortex-M4 (`thumbv7em-none-eabihf`) hard-float verification harness or RAM/Flash budget baseline existed for the redesigned stack. | Added direct `cargo`, `clang`, `ld.lld`, `llvm-nm`, and `llvm-size` verification targeting `thumbv7em-none-eabihf` with `fpv4-sp-d16` hard-float `f32` callbacks and a combined MFC + EMFC + Scanner firmware link check. |

### 2.2 Gap Matrix Mapped to `AGENTS.md` ("条款与软件回归")

Every row of the `AGENTS.md` specification-to-regression matrix is audited below alongside its redesign fix and test coverage entry point:

| `AGENTS.md` Implementation Scope | Normative Clauses & CT Evidence | Pre-Redesign Gap | Redesign Fix & Regression Entry Point |
| --- | --- | --- | --- |
| **Duplicate MAC & BOI Persistence** | Vol. 3 §2-3, §5-4.2.3; `DeviceNet_PCTS.pdf` (PUB00167 Rev. CT-31) BOI invalid-value case | Missing Class `0x03` Attr `1` (MAC ID), Attr `2` (Baud Rate), Attr `4` (Bus-Off Counter), Inst `0` Attrs `1..=3`; BOI Attr `3` returned `0x14` (`AttributeNotSupported`) when `NoStorage`, breaking CT `SET 2 -> 0x09` checks; `NetworkAccess::receive_duplicate` overwrote `self.pending` unconditionally when `Online`. | Added `BaudRate`, Class `0x03` Inst `0` (`1..=3`) and Inst `1` (`1..=5`), deterministic BOI validation (`[0\|1]` before checking storage -> `0x09`/`0x13`/`0x15` vs `0x0E` if `NoStorage`), `ReceiveBusy` guard in `NetworkAccess::receive_duplicate`, and `NonvolatileStore::clear_all` for Identity Reset Type 1. Tests: `crates/devicenet-device/tests/persistence.rs`, `crates/devicenet-ffi/tests/c/persistence.c`. |
| **Group 2 Only Alloc / Explicit / Poll / Release** | Vol. 3 §3-5, §3-11, §3-14, §3-15 | Poll state duplicated across `ConnectionSet` and `AdditionalConnections`; `output_size == 0` Poll never set Run bit (`event = Some(false)`); asymmetric Poll + COS allocation order; missing Class `0x02` Inst `0` & Inst `1` Attr `1` (`Object_list`). | Unified `PredefinedSet<IO_CAP>` + `IoSlot<IO_CAP>` single owner for Instance 2; symmetric Poll/COS Instance 2 rules; Vol. 3 §3-11.2 Run/Idle semantics (0-byte Poll command is Idle); full Class `0x02` `Object_list` enumeration via `ObjectDictionary::class_ids`. Tests: `crates/devicenet-host/tests/group2.rs`, `crates/devicenet-ffi/examples/group2_session.c`. |
| **UCMM Open/Close, 4 Short Formats, High MACs** | Vol. 3 §2-7.2, Table 2-7.4, §2-7.3, §2-9.3, §3-3, §3-5.1.3 | UCMM device could not accept Predefined Poll/Explicit without external `PredefinedWorkspace`; single shared `ExplicitFragmentEngine` caused Instance 1 vs Instance 6 cross-port starvation/busy failures. | `UcmmTransport` owns both `predefined_port` (Inst 1) and `ucmm_port` (Inst 6) plus `PredefinedSet<IO_CAP>`. `MessageBodyFormat` (`8/8`, `8/16`, `16/16`, `16/8`) shared in `devicenet-core`. Tests: `crates/devicenet-device/tests/ucmm_connection.rs`, `crates/devicenet-device/tests/ucmm_formats.rs`, `crates/devicenet-host/tests/ucmm.rs`. |
| **Explicit & I/O Fragmentation, Snapshots, Duplicate Final ACK** | Vol. 3 §2-9.2, §2-9.3; `DNetCT.exe` (SHA-256 `5446C9AC...`) RVA `0x1012E0` / `0x101960` & GT-2000-D #55–63 | External `FragmentedDevice` wrapper + `FfiWorkspaces` raw pointer list; `Device::dispatch` reported capacity `7` instead of `EXP_CAP`; hardcoded `MAX_POLL_DATA = 16`. | Integrated `ExplicitFragmentEngine<EXP_CAP>` inside `Device`; Class `0x05` Attrs `7`/`8` uniformly report `EXP_CAP`; `last_rx_receipt()` tracks per-port duplicate final fragment re-ACK; `IO_CAP` compile-time parameterized (`16..=255`). Tests: `crates/devicenet-device/tests/fragmented_poll.rs`, `crates/devicenet-emfc/tests/explicit_transport.rs`, `crates/devicenet-ffi/tests/c/explicit_fragments.c`. |
| **5 Predefined I/O Modes (Poll, Strobe, Multicast, COS, Cyclic)** | Vol. 3 §3-5, §3-8, §3-10–§3-13; CIP Vol. 1 §5A-31 | Hardcoded `COS_SAMPLE_MS = 1` forced 1 kHz MCU wakeups; split `PollIo` ownership; asymmetric `COS` -> `Poll` rejection; missing Class `0x05` Inst `0` attrs `2..=3`. | Configurable `cos_sample_period_ms` (`0` = notify/heartbeat only) + `Device::notify_cos_dirty()`; symmetric Instance 2 conflict checks; Class `0x05` Inst `0` attrs `1..=3` + Class `0x2B` Ack Handler Inst `0`/`1`. Tests: `crates/devicenet-device/tests/predefined_commands.rs`, `crates/devicenet-device/tests/cos_cyclic.rs`, `crates/devicenet-host/tests/io.rs`, `crates/devicenet-ffi/tests/c/predefined_io.c`. |
| **Host Commissioning, Mixed Nodes, Recovery, Proxy** | Vol. 3 §2-3, §3-15.1–.3 | `Scanner` consumed `17,408` bytes for default 4-peer configuration (`B=128` coupled to I/O + `[u64; 64]` per proxy); `Group2Client`/`UcmmClient` lacked fragmentation; `0x0B/0x02` reconcile waited `retry_ms`. | Separated `EXP_CAP` & `IO_CAP`, eliminated redundant `ExplicitExchange`/`Tool` buffers, replaced `[u64; 64]` with `[(MacId, u64); T]` (cutting `Scanner<4,8,128,32,2,16>` to `<= 8,704` bytes), added built-in fragmentation to `Group2Client`/`UcmmClient`, and retried `Allocate` immediately after `Control::Reconcile` release. Tests: `crates/devicenet-host/tests/scanner_network.rs`, `crates/devicenet-host/tests/proxy.rs`, `crates/devicenet-host/tests/scanner_mixed.rs`, `crates/devicenet-ffi/tests/c/scanner_mesh.c`. |
| **MFC / EMFC Assemblies, INT/REAL Exclusion, S-Series** | CIP Vol. 1 §5A-35–§5A-39, §6-29, §6-39; `CIP_PCTS.pdf` (PUB00166R27) §4.33–§4.37 | 15-method `ProcessData` bloat; 80% MFC/EMFC duplication; `DataType` Attr `3` crashed with `ResourceUnavailable` without app `read_standard`; `0x30/1/12` checked only `formats[0]`; missing Class `0x04` Inst `0`/Attr `4` and `0x30..=0x33` Inst `0` attrs `2..=3`. | `SemiconductorDevice` + `FlowControllerProfile<D, SENSORS>` + `NumericState` (RAM default `0xC3` with optional NV sync & coherent `active_representation()` for `0x30/1/12`); dynamic Class `0x04` Inst `0` & Attr `4`; full `0x30..=0x34` Inst `0` attrs `1..=3, 99`; `PerformDiagnostics` (`0x4E`) ID check & `GasList` (`0x34/0` `0x4B`). Tests: `crates/cip-semiconductor-objects/README.md`, `crates/devicenet-emfc/tests/real_profile.rs`, `crates/devicenet-mfc/tests/actuator.rs`, `crates/devicenet-ffi/tests/c/profile_int.c`, `crates/devicenet-ffi/tests/c/profile_real.c`, `crates/devicenet-ffi/tests/c/profile_isolation.c`. |
| **Identity 7 Required Attrs & Post-Reply Reset** | CIP Vol. 1 §5A-2.3/.4; Vol. 3 §5-3 | Missing `Reset` Type `1` (`RestoreDefaults` + NV clear); `identity == None` fell through to `PathDestinationUnknown`. | `Identity` required in `DeviceConfig`; `ResetKind::PowerCycle` (Type `0`) & `ResetKind::RestoreDefaults` (Type `1`) parsed in `Identity::parse_reset`, executed after confirmed `0x85` reply on wire. Tests: `crates/devicenet-ffi/tests/c/product_identity.c`, `crates/devicenet-host/tests/ucmm.rs`. |

### 2.3 CT31.4-DN & Version Delta Evidence Notes

- **Tool Baseline:** `C:\ODVA\CT31.4_DeviceNetConform\DNetCT.exe` (SHA-256: `5446C9AC3858661613ED9E8C2B19AD74E9596F160ACF942D97274269111BFDFA`), configured per `DeviceNet Protocol Test Procedure.pdf` (v2.7), `DeviceNet_PCTS.pdf` (PUB00167, Rev. CT-31), and `CIP_PCTS.pdf` (PUB00166R27, §4.33–§4.37 for Semiconductor objects `0x30..=0x34`).
- **Targeted Disassembly & Capture Verification (`GT-2000-D.log` records #55–63):**
  - `DNetCT.exe` frame builder at RVA `0x101960` (`VA 0x501960`, `ret 8`, base `0x400000`) writes length `3` at context offset `+0x422`, fragment ACK control `0xC0 | count` at `+0x41B`, and ACK status at `+0x41C`.
  - Test routine at RVA `0x1012E0` (`VA 0x5012E0`, string resources `0xFB`/`0xFC`) sends an erroneous first-fragment ACK `0x414 [81 C3 00]` (RVA `0x101441`, count `3`, status `0`) followed by a valid ACK `0x414 [81 C0 00]` (RVA `0x10146D`, count `0`, status `0`), expecting the DUT to retransmit fragment 0 on the wrong count and advance to `0x413 [81 41 06 07 08 09 0A 11]` on count `0` (Vol. 3 §2-9.3).
  - `ExplicitFragmentEngine<N>` enforces exact ACK count matching and single-retry after wire TX confirmation (`tx_result(true)`), matching both the CT31.4 capture and Vol. 3 Table 2-9.5/2-9.6.
- **CIP Vol. 1 Ed. 3.38 (CT31.4-DN) vs Ed. 3.37 (Local Spec) Tracking:**
  - CT logs declare Vol. 1 Ed. 3.38 and Vol. 3 Ed. 1.16. Where CT31.4 expectations differ from local Vol. 1 Ed. 3.37 (e.g., Class `0` attribute expectations on `0x02`/`0x03`/`0x04`/`0x05`/`0x30..=0x34`, BOI invalid-value handling when storage is absent or read-only, and S-series `Data_Type`/`Exception_Status` checks in `CIP_PCTS.pdf` §4.33–4.37), the stack exposes compliant Class `0` attributes (`1..=3` plus `99` on S-series) and documents any edition-specific behavior alongside regression fixtures.

---

## 3. Target Architecture & Crate Boundaries

```text
                devicenet-core  (#![no_std], #![forbid(unsafe_code)])
               /       |        \
              /        |         \
             v         v          v
devicenet-device   cip-semiconductor-objects   devicenet-host
(#![no_std],       (#![no_std],                (#![no_std],
 #![forbid(unsafe)]) #![forbid(unsafe)])        #![forbid(unsafe)])
        \              |                         /
         \             |                        /
          +----+-------+                       /
               |                              /
               v                             /
       devicenet-mfc & devicenet-emfc       /
       (#![no_std], #![forbid(unsafe)])    /
               \         |                /
                v        v               v
                 devicenet-ffi  (#![no_std], #![deny(unsafe_op_in_unsafe_fn)])
```

### Strict Dependency Invariants

- **`devicenet-core`**: Zero dependencies. Defines `MacId`, `BaudRate`, `CanFrame`, `FrameError`, `ReceiveBusy`, `Node`, `TaggedNode`, `ObjectPath`, `Request`, `ResetKind`, `CipError`, `ExplicitError`, `ObjectDictionary`, `CipClass`, `RoutedDictionary`, `DeclaredDictionary`, `ExtendedDictionary`, `StaticDictionary`, `DuplicateClass`, `ExplicitFragmentEngine<N>`, `IoFragmenter`, `IoReassembly`, `ExplicitGroup`, `MessageBodyFormat`, `decode_explicit_path`, `encode_padded_epath`, `NetworkAccess`, `NetworkState`, `objects::Identity`, `UCMM_INSTANCE`, and `UcmmResponder`.
- **`devicenet-device`**: Depends **only** on `devicenet-core`. Completely device-profile agnostic. Features: `default = ["group2-only", "poll"]`, `group2-only`, `ucmm`, `poll`, `bit-strobe`, `multicast-poll`, `cos`, `cyclic`.
- **`cip-semiconductor-objects`**: Depends **only** on `devicenet-core`. Implements `SemiconductorDevice`, `DeviceCapabilities`, `FlowControllerProfile<D, SENSORS>`, `NumericState`, Assembly `0x04` layouts/codecs, and S-series objects `0x30..=0x34`.
- **`devicenet-host`**: Depends **only** on `devicenet-core` (`devicenet-device` appears solely in `[dev-dependencies]` for loopback interoperability tests).
- **`devicenet-mfc` & `devicenet-emfc`**: Depend **only** on `devicenet-core`, `devicenet-device`, and `cip-semiconductor-objects`; completely independent of each other.
- **`devicenet-ffi`**: Depends on `devicenet-core` and optional `devicenet-device`, `devicenet-mfc`, `devicenet-emfc`, `devicenet-host` gated by Cargo features. Enforces `#![deny(unsafe_op_in_unsafe_fn)]` at the C ABI boundary.

---

## 4. Key Protocol Fixes & Data Consistency Guarantees

### 4.1 Unified `Device` & Dual Independent Explicit Fragmentation Ports

- **`Device<D, S = NoStorage, const EXP_CAP: usize = 64, const IO_CAP: usize = 16>`** embeds `Transport<EXP_CAP, IO_CAP>` directly, replacing `FragmentedDevice` and `PredefinedWorkspace`.
- Compile-time assertions enforce `EXP_CAP >= 7 && EXP_CAP <= u16::MAX as usize` and `IO_CAP >= 16 && IO_CAP <= 255`.
- `Device::new(config: DeviceConfig, dictionary)` and `Device::init_in_place(slot: &mut MaybeUninit<Self>, config, dictionary)` eliminate large stack temporaries on bare-metal Cortex-M4 targets.
- **Dual Explicit Ports:** Under `DeviceMode::Ucmm`, `UcmmTransport<EXP_CAP, IO_CAP>` owns two separate `ExplicitPortState<EXP_CAP>` instances: `predefined_port` (Connection Instance `1`) and `ucmm_port` (Connection Instance `6`). Concurrent multi-frame explicit exchanges on Instance `1` and Instance `6` never share or starve each other's reassembly/TX buffers.
- **Consistent Explicit Capacity:** `Connection` Object (`0x05`) Attributes `7` and `8` return `EXP_CAP as u16` consistently across both CAN wire requests and local `Device::dispatch` calls.

### 4.2 Unified `PredefinedSet<IO_CAP>`, Instance 2 Sharing & Run/Idle Semantics

- **`PredefinedSet<IO_CAP>`** owns `explicit: Endpoint`, `instance2: IoSlot<IO_CAP>`, optional `strobe`, `multicast`, and `producer` (`CosCyclic<IO_CAP>`). Because `UcmmTransport` embeds `PredefinedSet<IO_CAP>` alongside `UcmmResponder`, UCMM-capable devices natively support Predefined Explicit + all 5 I/O modes without external workspace wiring.
- **Single Source of Truth for Instance `2`:** `IoSlot<IO_CAP>` tracks `owner: Option<Instance2Owner>` (`Poll` vs `EventCompanion { ack_suppressed }`), eliminating the legacy `ConnectionSet.poll` vs `AdditionalConnections.endpoints[0]` split.
- **Symmetric Allocation Choice Rules:** If `COS`/`Cyclic` requires companion Instance `2` (`output_size > 0` or non-empty ACK consumer), it conflicts with `Poll` (`0x02`) in **both** allocation orders (`Poll` first or `COS`/`Cyclic` first, returning `(0x02, 0x04)`). Conversely, input-only/ACK-suppressed/empty-ACK `COS`/`Cyclic` is compatible with `Poll` in both orders.
- **Poll Run/Idle Semantics (Vol. 3 §3-11.2):** In `PollIo::receive`, a 0-byte Poll command frame is always treated as an **Idle** command (`self.event = Some(!data.is_empty())` -> `false`, Extended Device Status `7`), even when `output_size == 0`, while still feeding the Poll watchdog and sampling the input Assembly.
- **Configurable COS Sampling:** `DeviceConfig::cos_sample_period_ms` (default `1` ms) can be set to `0` (or updated via `Device::set_cos_sample_period_ms`) so MCU applications wake only on `Device::notify_cos_dirty()` or EPR heartbeat.

### 4.3 Mandatory CIP & DeviceNet Base Objects (`0x01..=0x05`, `0x2B`)

| Class | Object | Implemented Attributes & Services |
| --- | --- | --- |
| `0x01` | Identity | Required in `DeviceConfig`. Inst `0` attrs `1..=3` (`= 1`). Inst `1` `Get_Attributes_All` (`0x01`), `Get_Attribute_Single` (`0x0E`, attrs `1..=7`), `Reset` (`0x05`) supporting `ResetKind::PowerCycle` (`[] \| [0]`) and `ResetKind::RestoreDefaults` (`[1]`, clears `NonvolatileStore::clear_all()`, resets `BOI = false`, resets application) executed only after confirmed wire `0x85` response. |
| `0x02` | Message Router | Inst `0` attrs `1..=3` (`= 1`). Inst `1` Attr `1` (`Object_list`: `UINT` count + sorted deduplicated `UINT` IDs combining built-in `0x01, 0x02, 0x03, 0x05` [+ `0x2B` when `cos`/`cyclic`] + `dictionary.class_ids(...)`) and Attr `2` (`Number Available`). |
| `0x03` | DeviceNet | Inst `0` attrs `1..=3` (`Revision = 2`, `Max = 1`, `Count = 1`). Inst `1`: Attr `1` (`MAC ID`, `USINT` RO), Attr `2` (`Baud Rate`, `USINT` `0=125k, 1=250k, 2=500k` RO), Attr `3` (`BOI`, `BOOL` — validates exact 1-byte `[0\|1]` first so invalid values return `0x09`/`0x13`/`0x15` even under `NoStorage`, returning `0x0E` if no store is bound or `0x19` on store write failure while preserving old value), Attr `4` (`Bus-Off Counter`, `USINT` saturating RO), Attr `5` (`Allocation Info`: `[allocation, master_mac_or_0xff]`). |
| `0x04` | Assembly | Implemented in `FlowControllerProfile` (and user `ObjectDictionary`). Inst `0` attrs `1..=3` (`Revision = 2`, dynamic `Max Instance`, dynamic `Num Instances` reflecting `DeviceCapabilities`). Inst `N` Attr `3` (`Data`) & Attr `4` (`Size` `UINT` RO). |
| `0x05` | Connection | Inst `0` attrs `1..=3` (`Revision = 1`, dynamic `Max Instance`, `Number of Instances`). Inst `1..=5` (Predefined) and `6` (`UCMM_INSTANCE`), reporting `EXP_CAP` for Attrs `7`/`8` and supporting `Delete` (`0x09`) and `Apply_Attributes` / EPR (`9`) / Watchdog Action (`12`). |
| `0x2B` | Acknowledge Handler | Pre-instantiated when `cos` or `cyclic` is enabled on non-`Local` modes. Inst `0` attrs `1..=3`, Inst `1` attrs `1, 2, 3, 6, 7` (with `encode_padded_epath`), and `take_retry_limit_reached()` exposure. |

### 4.4 `NetworkAccess` Backpressure & Generation Tokens

- `NetworkAccess::receive_duplicate(&mut self, frame: &CanFrame) -> Result<bool, ReceiveBusy>` returns `Err(ReceiveBusy)` when `Online`, an incoming duplicate-MAC check request (`data[0] & 0x80 == 0`) arrives, and `self.pending.is_some()`. An in-flight defense frame is never clobbered.
- `NetworkAccess` and `Device` implement `TaggedNode` (`pending_transmission` / `complete_transmission`), bumping `tx_generation` on `reset()`, `bus_off()`, and confirmed completions so stale driver TX callbacks cannot retire newer frames.

### 4.5 Semiconductor Profiles, Snapshots & `NumericState` Coherence

- **`SemiconductorDevice` & `FlowControllerProfile<D, const SENSORS: u16>`:** Replaces `ProcessData` with 12 focused methods (`capabilities`, `product_name`, `int_inputs`, `apply_int_outputs`, `real_inputs`, `apply_real_outputs`, `read_standard`, `write_standard`, `supervisor_state`, `supervisor_event`, `supervisor_command`, `reset_application`). `Mfc<A>` wraps `FlowControllerProfile<A, 1>` (`0x1A`); `Emfc<A>` wraps `FlowControllerProfile<A, 3>` (`0x27`).
- **Snapshot Anti-Tearing & Atomic Output Validation:** Multi-frame input Assemblies sample once via `int_inputs()` or `real_inputs()` at the start of transmission (`PollIo` / `CosCyclic`), guaranteeing frame-to-frame coherence. Output Assemblies (`7`, `8`, `19`, `20`) decode and validate exact byte length, finite IEEE-754 `f32` (`RealField::decode_f32`), `ValveOverride::from_raw`, active INT/REAL lock, and `ensure_output_writable` (`SupervisorState::Idle | Executing`, rejecting `SelfTesting`/`SelfTestException`/`Abort`/`CriticalFault` with `0x10` `DeviceStateConflict`) *before* invoking `apply_int_outputs` / `apply_real_outputs`.
- **`NumericState` Coherence & Reset Semantics:**
  - Per-instance `Data_Type` (`0x31..=0x33` Attr `3`) defaults to `DataType::Int` (`0xC3`) in RAM and optionally synchronizes with `read_standard`/`write_standard` (falling back cleanly on `AttributeNotSupported` / `ResourceUnavailable`).
  - `Exception_Status` (`0x30/1/12`) queries `NumericState::active_representation()`, ensuring coherent INT vs REAL status reporting whether driven by active I/O connections or explicit `Data_Type` selection.
  - `ResetKind::PowerCycle` retains NV `Data_Type`; `ResetKind::RestoreDefaults` resets all cached formats to `DataType::Int` (`0xC3`) and writes `0xC3` to active NV slots.
- **S-Series Completeness:** `0x30..=0x34` Inst `0` supports attrs `1, 2, 3, 99`; `0x30/1` `PerformDiagnostics` (`0x4E`) rejects IDs `1..128` (`0x20` `InvalidParameter`); `0x34/0` supports `Gas_List` (`0x4B`); `0x31/inst/35` cross-validates `GasCalibration` availability.

### 4.6 `devicenet-host` Fragmentation, Memory Reduction & Reconcile Retry

- **`Group2Client<const EXP_CAP: usize = 64, const IO_CAP: usize = 16>`** and **`UcmmClient<const EXP_CAP: usize = 64>`** embed `ExplicitExchange<EXP_CAP>` (plus `IoFragmenter` / `IoReassembly` for `Group2Client`), supporting full multi-frame explicit exchanges and fragmented Poll I/O directly.
- **`Group2Proxy<const T: usize, const EXP_CAP: usize = 64>`** eliminates the redundant `Tool::request` buffer and replaces the 512-byte-per-peer `reuse: [u64; 64]` array with `reuse: [(MacId, u64); T]`.
- **`Scanner<const N: usize, const C: usize, const EXP_CAP: usize = 128, const IO_CAP: usize = 32, const T: usize = 2, const ACK_CAP: usize = 0>`** decouples `EXP_CAP` from `IO_CAP` and `ACK_CAP`, cutting `Scanner<4, 8, 128, 32, 2, 16>` from `17,408` bytes to `<= 8,704` bytes, implements `TaggedNode`, provides `Scanner::init_in_place` from `Scanner::EMPTY`, and retries `Allocate` immediately after `Control::Reconcile` (`0x0B/0x02`) release on Group 2 instead of waiting `retry_ms`.

---

## 5. Rust & C11 FFI Interface Changes (`DN_ABI_VERSION = 2`)

> **Implementation Status:** `devicenet-ffi` (`DN_ABI_VERSION = 2`) implements the redesigned C11 ABI below and passes all Windows x64 C11 and Cortex-M4F static-link/zero-heap checks.

| Aspect | Legacy C ABI (`DN_ABI_VERSION = 1`) | Redesigned C ABI (`DN_ABI_VERSION = 2`) |
| --- | --- | --- |
| **Header Layout** | 6 headers (`devicenet.h`, `devicenet_device_ext.h`, `devicenet_fragmented.h`, `devicenet_profiles_v3.h`, `devicenet_host.h`, `devicenet_scanner.h`) | 3 consolidated headers: `devicenet.h` (core + unified Device API), `devicenet_profiles.h` (`DN_ENABLE_MFC` / `DN_ENABLE_EMFC` typed structs & callbacks), `devicenet_host.h` (`dn_host_*`, `dn_group2_*`, `dn_ucmm_*`, `dn_scanner_*`). |
| **Device Storage** | Up to **4 separate buffers** (`dn_device_storage_t` 256B + `dn_product_storage_t` + `dn_explicit_storage_t` + `dn_predefined_storage_t`) linked via an **`unsafe` intrusive raw-pointer list** (`FfiWorkspaces`). | **Single buffer** `dn_device_storage_t` (`DN_DEVICE_STORAGE_BYTES = 1536u`, `DN_ALIGNAS(8)`) holding `Device` (`EXP_CAP = 64`, `IO_CAP = 16`), callbacks, NV store, and product info inline. Zero raw pointer lists. |
| **Profile Callbacks** | 3 parallel ABIs (`v1`, `v2`, `v3`) duplicated for MFC and EMFC. | Single canonical `dn_mfc_callbacks_t` / `dn_emfc_callbacks_t` with `void *ctx`, required INT callbacks, optional nullable REAL / standard / supervisor / reset (`reset_type`) pointers, and explicit `supports_actuator` / `supports_gas_calibration` flags, **copied by value** at init (`callbacks_bytes == sizeof(*callbacks)`). |
| **Initialization & Binding** | Strict multi-step workspace binding order; stack temporaries during init. | In-place `MaybeUninit` initialization (`dn_device_init`, `dn_mfc_init`, `dn_emfc_init`, `dn_group2_init`, `dn_ucmm_init*`, `dn_scanner_init`) with zero >1 KiB stack copies. `dn_device_bind_storage` (once before `Online`) and `dn_device_set_product_info` (before `Online`, usable on both generic and profile devices). |
| **Session Explicit & Poll** | `dn_group2_explicit` / `dn_ucmm_explicit` / `dn_group2_poll` capped at `<= 8` bytes; `dn_group2_result_t` held a single `dn_can_frame_t`. | Built-in fragmentation up to `DN_SESSION_EXPLICIT_CAP = 64u` and `DN_SESSION_IO_CAP = 16u` (`DN_GROUP2_STORAGE_BYTES = 512u`, `DN_UCMM_STORAGE_BYTES = 512u`). Buffer-based `dn_group2_take_result` / `dn_ucmm_take_result` returning `DN_TOO_SMALL` without consuming on undersized buffer. |
| **Scanner Storage** | `DN_SCANNER_STORAGE_BYTES = 17408u`. | `DN_SCANNER_STORAGE_BYTES = 10240u` (`N=4, C=8, EXP_CAP=128, IO_CAP=32, T=2, ACK_CAP=16`). |
| **Error Codes** | Mixed ranges across headers. | Collision-free `dn_status_t`: Core `0..-15`, Host Ping `-16..-31`, Client/Session/Scanner `-32..-47`, positive CIP status `0x01..=0xFF`, app callback codes `DN_APP_OK=0`, `DN_APP_UNAVAILABLE=1`, `DN_APP_INVALID_VALUE=2`, `DN_APP_CIP_STATUS(code)`. |

---

## 6. Static Memory Budget & Verification Matrix

### 6.1 Static Footprint Targets & Verified Rust Layouts

| Component | Target Configuration | Budget / Limit | Verification Status |
| --- | --- | --- | --- |
| `Group2Client<64, 16>` | `EXP_CAP = 64`, `IO_CAP = 16` | `<= 512` B (`DN_GROUP2_STORAGE_BYTES = 512u`) | Verified via `devicenet-host` unit test (`default_scanner_footprint_is_compact_for_mcu_targets`) |
| `UcmmClient<64>` | `EXP_CAP = 64` | `<= 512` B (`DN_UCMM_STORAGE_BYTES = 512u`) | Verified via `devicenet-host` unit test |
| `Scanner<4, 8, 128, 32, 2, 16>` | 4 peers, 8 I/O, 128B Exp, 32B I/O, 2 tools, 16B ACK | `<= 8,704` B on 64-bit (`DN_SCANNER_STORAGE_BYTES = 10240u`) | Verified via `devicenet-host` unit test |
| `DeviceSlot` (`Device` + callbacks + NV) | `EXP_CAP = 64`, `IO_CAP = 16` (UCMM + all 5 I/O modes) | `<= 1,536` B (`DN_DEVICE_STORAGE_BYTES = 1536u`) | Enforced by compile-time `const` size assertion in `devicenet-ffi` and verified across Windows x64 + Cortex-M4F builds |

### 6.2 Cortex-M4 (`thumbv7em-none-eabihf`) & Cross-Platform Verification Matrix

> **Host Toolchain Scope:** Verified on Windows x64 with `rustc 1.99.0-nightly` and LLVM 22.1.6 (`clang`, `ld.lld`, `llvm-nm`, `llvm-size`) targeting `thumbv7em-none-eabihf`. Because `arm-none-eabi-gcc`, `qemu-system-arm`, and Python `unicorn` are not installed on this host, Cortex-M4F runtime execution on emulated ARM hardware was not executed locally; instead, runtime functional execution was verified via the 16 native Windows x64 C11 executables (including `cortex_m4_firmware.c`), while Cortex-M4F hard-float (`fpv4-sp-d16`) compilation, freestanding static ELF linking (`--gc-sections --no-undefined --entry=main`), zero-heap symbol auditing (`llvm-nm`), and static RAM/Flash section sizing (`llvm-size`) were verified directly against `target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a`.

| Verification Gate | Target / Command | Measured Result & Pass Criteria | Status |
| --- | --- | --- | --- |
| **1. `no_std` & Feature Matrix** | `cargo check --workspace --no-default-features --locked` + 9 `thumbv7em-none-eabihf` per-crate / `--all-features` checks | **10/10 commands exited 0 with 0 warnings**, zero `std`/`alloc` dependencies | **PASS** |
| **2. Rust Unit, Integration & Clippy** | `cargo test --workspace --all-features --locked`, `cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | `--all-features`: **234 passed, 0 failed** (98 unit + 136 integration); default features: **227 passed, 0 failed**; Clippy `-D warnings`: **0 warnings** | **PASS** |
| **3. Windows x64 C11 Staticlib & C Tests** | `cargo rustc --locked -p devicenet-ffi --release --all-features --crate-type staticlib -- --cfg devicenet_staticlib` + `clang -std=c11 -Wall -Wextra -Werror` on all 4 `examples/*.c` & 12 `tests/c/*.c` | **16/16** C examples & regression tests compiled with **0 warnings** and executed with **exit code 0** | **PASS** |
| **4. Cortex-M4F Static ELF, Zero-Heap & Section Sizes** | `thumbv7em-none-eabihf` staticlib + `clang -mcpu=cortex-m4 -mfpu=fpv4-sp-d16 -mfloat-abi=hard -ffreestanding -fno-builtin -Os` + `ld.lld --gc-sections --no-undefined --entry=main` | **4/4 freestanding ELFs linked cleanly**; **0** `__rust_(alloc\|realloc\|dealloc)` / `malloc`/`calloc`/`realloc`/`free` symbols in `llvm-nm --defined-only` | **PASS** |

*Measured `llvm-size` / `llvm-size -A` Cortex-M4F (`thumbv7em-none-eabihf`) Flash/RAM section breakdown:*

| Cortex-M4F Image | Berkeley `text` (Flash) | `data` (RAM) | `bss` (RAM) | Total (`dec`) | Detailed Section Breakdown |
| --- | ---: | ---: | ---: | ---: | --- |
| `target/m4-check/cortex_m4_firmware.elf` (Combined MFC + EMFC + Scanner) | 111,803 B | 48 B | 14,336 B | 126,187 B | `.text = 95,378 B`, `.rodata = 16,361 B`, `.ARM.exidx = 64 B`, `.data = 48 B`, `.bss = 14,336 B` |
| `target/m4-check/explicit_fragments.elf` | 78,322 B | 0 B | 1,536 B | 79,858 B | `llvm-size` Berkeley (`text + data + bss`) |
| `target/m4-check/profile_real.elf` (`f32` hard-float) | 76,722 B | 0 B | 3,072 B | 79,794 B | `llvm-size` Berkeley (`text + data + bss`) |
| `target/m4-check/scanner_mesh.elf` | 147,987 B | 0 B | 15,440 B | 163,427 B | `llvm-size` Berkeley (`text + data + bss`) |
