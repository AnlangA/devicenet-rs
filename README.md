# devicenet-rs

面向 MCU 与工控机的 `#![no_std]`、零堆内存 DeviceNet 协议栈。所有 6 个 Rust 库 crate 均启用 `#![forbid(unsafe_code)]`，`devicenet-ffi` 启用 `#![deny(unsafe_op_in_unsafe_fn)]` 并将全部 FFI 槽位生命周期收口于单一受审 `slot::FfiSlot` 模块。默认特性组合为 **Group 2 Only 从机 + Poll**；UCMM、其余预定义 I/O 模式、半导体设备 profile 与多节点主站均可通过 Cargo feature 按需裁剪。所有缓冲区与状态机在编译期确定静态容量，由同步、非阻塞的 `Node` / `TaggedNode` 接口驱动。

架构重设计说明、与 `plan.md` / `AGENTS.md` 的逐项对照矩阵以及实测内存预算见 **[架构重设计与规范文档](docs/REDESIGN.md)**。

## 软件能力

| Crate | 定位与核心实现 |
|---|---|
| `devicenet-core` | `MacId`、`BaudRate`、经典 CAN 帧、`protocol::can_id` 统一 CAN ID 编解码（`Group1Message` / `Group2Message` / `group{1,2,3}_id` / `ucmm_*_id`）、`Node` / `TaggedNode`、`CipError` / `ExplicitError`（含 `CipError` <-> `CipGeneralStatus` 对齐与统一 `ObjectDictionary::dispatch -> Result<usize, ExplicitError>`）、`ResetKind`、静态对象字典（`StaticDictionary` / `ExtendedDictionary` / `DeclaredDictionary`）、共享短格式路径与 padded EPATH 编解码（`MessageBodyFormat` / `encode_padded_epath`）、`NetworkAccess`、`UcmmResponder` + 类型安全 `UcmmBodyFormats`、`Identity`，以及显式与 I/O 分片引擎（`ExplicitFragmentEngine`、`IoFragmenter`、`IoReassembly`）。 |
| `devicenet-device` | 通用从机 `Device<D, S, EXP_CAP, IO_CAP>`（默认 `EXP_CAP = 64, IO_CAP = 16`）与 `DeviceConfig`（支持 `init_in_place`、`UcmmBodyFormats`、`SwitchConfig` 与 `IndicatorStatus`）、完整基础对象（`0x01` Identity 含 Type 0/1 复位、`0x02` Message Router 含 `Object_list`、`0x03` DeviceNet 含 MAC/波特率/BOI/Bus-Off 计数/硬件拨码属性 `6..=9`、`0x05` Connection、`0x2B` Acknowledge Handler）、统一 `Device::dispatch -> Result<usize, ExplicitError>`、模块化 `predefined/` 连接集（Poll、Bit-Strobe、Multicast Poll、COS、Cyclic）及独立双显式端口（Predefined Instance 1 与 UCMM Instance 6）。 |
| `cip-semiconductor-objects` | `#![no_std]` 半导体流控标准对象层：16 方法 `SemiconductorDevice` 契约、`DeviceCapabilities`、独立 `assembly` 模块（含单一规范字节长度表与 `host-codec` 编解码）、共享 `FlowControllerProfile<D, SENSORS>`（Assembly `0x04` 含 Class `0` / `Size` / 厂商 Assembly `100..=199`）、`NumericState`（默认 `INT` 含可选 NV `Data_Type` 持久化与一致性 `Exception_Status`），以及拆分后的 `standard/{supervisor,sensor,actuator,controller,gas_cal,types}`（`0x30..=0x34`）。 |
| `devicenet-mfc` / `devicenet-emfc` | 基于 `FlowControllerProfile` 的零重复薄封装，API 完全对称（统一 `identity()`、`SENSOR_INSTANCES`、精简根导出与默认 Rust 容量 `EXP_CAP = 64, IO_CAP = 32`）。`Mfc` / `MfcDevice`（`0x1A`，`SENSOR_INSTANCES = 1`，Assembly `{2, 6, 7, 8, 14, 18, 19, 20}`）与 `Emfc` / `EmfcDevice`（`0x27`，`SENSOR_INSTANCES = 3`，另含上游压力/温度 Assembly `{21, 23}` 及 S-Gas Calibration `0x34`）。两者默认 Poll 映射均为输入 `2`、输出 `7`。 |
| `devicenet-host` | `HostPing`（Node Ping）、`Group2Admission`（双 UCMM Open 检查与低地址控制器竞争检测）、内置显式与 Poll I/O 分片的 `Group2Client<EXP_CAP, IO_CAP>` 与 `UcmmClient<EXP_CAP>`、`Group2Proxy<T, EXP_CAP>`，以及模块化轻量化多节点 `Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>`（`scanner/{mod,control,peer}`、`io/config`，支持 `init_in_place`、`TaggedNode` 与 `0x0B/0x02` 释放后立即重分配）。 |
| `devicenet-ffi` | 统一 C99/C11/C++ 接口：7 个头文件（3 个手写 ABI 头文件 + 4 个 `cbindgen` 自动生成的标准协议枚举头文件）、单一受审 `slot::FfiSlot` 生命周期与防重入守卫、单块静态 `dn_device_storage_t`（`4096 B`，`DN_IO_CAPACITY = 255u`）、按值拷贝的 `dn_mfc_callbacks_t` / `dn_emfc_callbacks_t` / `dn_nv_callbacks_t`、传感器校准与厂商 Assembly 钩子、内置分片会话接口及紧凑 `dn_scanner_*` 主站接口。 |

协议实现以 CIP Vol. 1 Ed. 3.37、DeviceNet Vol. 3 Ed. 1.16 为基线，并追踪 CT31.4-DN（Vol. 1 Ed. 3.38）实测证据与版差记录。详见[设备对象矩阵](crates/cip-semiconductor-objects/README.md)与[规范与测试索引](AGENTS.md)。

## 接入 Rust

- **通用从机与对象扩展：** 使用 `DeviceConfig::new(mac, identity)` 与 `Device::<D, S, EXP_CAP, IO_CAP>::new`（或 `init_in_place`）构建从机。`devicenet-device` 仅依赖 `devicenet-core`，应用可通过 `CipClass` + `StaticDictionary::with` 注册新类，或使用 `ExtendedDictionary` / `DeclaredDictionary` 为基础对象和 profile 扩展实例、属性或服务。`ObjectDictionary::dispatch` 与 `Device::dispatch` 统一返回 `Result<usize, ExplicitError>`。`EXP_CAP`（`7..=65535`，默认 `64`）同时约束本地 `dispatch` 与在线 Connection 属性 `7`/`8`；`IO_CAP`（`16..=255`，通用 `Device` 默认 `16`，`MfcDevice` / `EmfcDevice` 默认 `32`）参数化预定义 I/O 过程映像容量。
- **MFC / EMFC Profile：** 应用实现 16 方法 `SemiconductorDevice`（提供 `capabilities()`、原子 `int_inputs()` / `apply_int_outputs()`、可选 `real_inputs()` / `apply_real_outputs()`、`read_standard()` / `write_standard()`、Supervisor / `calibrate_sensor()` / `reset_application(ResetKind)` 及可选厂商 Assembly `100..=199` 钩子），由 `MfcDevice` 或 `EmfcDevice` 自动完成快照防撕裂、输出校验、INT/REAL 互斥锁定与 S 系列属性路由。[REAL 生命周期测试](crates/devicenet-emfc/tests/real_profile.rs) · [MFC 执行器测试](crates/devicenet-mfc/tests/actuator.rs)
- **传输、COS 采样与双显式端口：** `DeviceMode` 在编译期已启用模式中选择 `Local`、`Group2Only` 或 `Ucmm`；动态 UCMM 短格式通过类型安全 `UcmmBodyFormats` 配置。`Ucmm` 模式原生包含预定义连接集与相互独立的 Instance 1 / Instance 6 显式分片状态机。可通过 `DeviceConfig::with_cos_sample_period_ms(0)` 关闭 1 ms 周期采样，由应用主动调用 `Device::notify_cos_dirty()` 触发 COS 生产。[命令与组播测试](crates/devicenet-device/tests/predefined_commands.rs) · [UCMM 格式测试](crates/devicenet-device/tests/ucmm_formats.rs)
- **主站与代理：** 多节点调度使用 `Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>`（显式容量与 I/O 容量解耦，推荐 `init_in_place` 初始化）；单连接轻量场景可直接使用内置分片支持的 `Group2Client`、`UcmmClient` 或 `HostPing`。[多节点混合测试](crates/devicenet-host/tests/scanner_mixed.rs) · [主站显式分片测试](crates/devicenet-host/tests/scanner_explicit.rs)
- **驱动契约：** 单调毫秒驱动 `on_time` 与 `next_deadline`；`on_frame` 返回 `Err(ReceiveBusy)` 时保留原帧并在 TX 推进后按序重试；发送端推荐使用 `TaggedNode::pending_transmission` / `complete_transmission` 防止复位或 bus-off 后的旧 TX 令牌误确认。

## 接入 C11

- 公共核心类型、版本查询（`dn_stack_version()` / `dn_stack_version_len()`）、统一从机生命周期与持久化接口位于 [devicenet.h](crates/devicenet-ffi/include/devicenet.h)（自动包含 [devicenet_cip.h](crates/devicenet-ffi/include/devicenet_cip.h)）。启用 MFC 或 EMFC 时在包含前定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC`（自动引入 [devicenet_profiles.h](crates/devicenet-ffi/include/devicenet_profiles.h) 与 `cbindgen` 生成的 `devicenet_{semiconductor,mfc,emfc}.h`），仅使用单一规范类型化结构与 `dn_mfc_callbacks_t` / `dn_emfc_callbacks_t`（含实例隔离 `void *ctx`，按值拷贝存储）。
- 仅使用单一静态缓冲区 `dn_device_storage_t`（`DN_STORAGE_INIT` 初始化，`DN_DEVICE_STORAGE_BYTES = 4096u`，`DN_EXPLICIT_CAPACITY = 64u`，`DN_IO_CAPACITY = 255u`），在 `Online` 前可选调用 `dn_device_bind_storage` 与 `dn_device_set_product_info`，并可为 MFC/EMFC 挂载 `dn_device_set_sensor_calibration_callback` 与 `dn_device_set_vendor_assemblies`（`100..=199`）。
- 独立 C 主站与扫描器接口位于 [devicenet_host.h](crates/devicenet-ffi/include/devicenet_host.h)（使用 `--no-default-features --features host` 构建时可定义 `DN_HOST_ONLY`）：`dn_host_*`（`DN_HOST_STORAGE_BYTES = 512u`）、`dn_group2_*`（`DN_GROUP2_STORAGE_BYTES = 1024u`，内置 `64 B` 显式分片与 `255 B` Poll 分片）、`dn_ucmm_*`（`DN_UCMM_STORAGE_BYTES = 512u`，内置 `64 B` 显式分片），以及 `dn_scanner_*`（`4` 从机、`8` I/O 通道、`128 B` 显式体、`32 B` I/O 映像、`DN_SCANNER_STORAGE_BYTES = 10240u`）。集成细节见 [C SDK 说明](crates/devicenet-ffi/SDK.md)。

## 构建与验收

所有验证均通过直接 `cargo`、`rustc`、`cbindgen`、`clang`、`ld.lld`、`llvm-nm` 与 `llvm-size` 命令完成。

### 1. `no_std` 与特征矩阵检查

```sh
cargo check --workspace --no-default-features --locked
cargo check -p devicenet-core --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-device --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-device --no-default-features --features "ucmm,poll" --target thumbv7em-none-eabihf --locked
cargo check -p cip-semiconductor-objects --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-mfc --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-emfc --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-host --no-default-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-ffi --no-default-features --features "host" --target thumbv7em-none-eabihf --locked
cargo check --workspace --all-features --target thumbv7em-none-eabihf --locked
```

### 2. Rust 全量测试、文档与 Clippy

```sh
cargo fmt --all -- --check
cargo test --workspace --all-features --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
```

### 3. 头文件一致性、Windows x64 C11 与 Cortex-M0 零堆检查

```powershell
pwsh -File scripts/gen-headers.ps1 -Check
pwsh -File scripts/test-ffi.ps1 -CortexM0
```

### 4. Cortex-M4F (`thumbv7em-none-eabihf`) 交叉编译、硬浮点静态链接与零堆/内存核验

```sh
cargo rustc --locked -p devicenet-ffi --release --all-features --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC --target=thumbv7em-none-eabihf -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard -ffreestanding -fno-builtin -Os -c <file.c> -o target/m4-check/<name>.o
ld.lld --gc-sections --no-undefined --entry=main target/m4-check/<name>.o target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a -o target/m4-check/<name>.elf
llvm-nm --defined-only target/m4-check/<name>.elf
llvm-size -A target/m4-check/<name>.elf
```

> 物理 CAN 总线电气时序、真实硬件断电保持与完整 ODVA CT 实机一致性报告属于后续实机验收阶段。
