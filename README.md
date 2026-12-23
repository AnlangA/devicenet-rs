# devicenet-rs

面向 MCU（ARM Cortex-M0 / Cortex-M4F）与工控机（Windows / Linux）的纯 Rust `#![no_std]`、零堆内存 DeviceNet / CIP 协议栈（版本 `0.1.0`，Rust Edition `2024`，MSRV `1.88`，零外部依赖）。

- **安全与确定性：** 全部 7 个纯 Rust 库 crate 强制 `#![forbid(unsafe_code)]`；`devicenet-ffi` 强制 `#![deny(unsafe_op_in_unsafe_fn)]`，将全部 FFI 槽位生命周期与防重入守卫收口于单一受审模块 `slot::FfiSlot`。
- **零堆与编译期定容：** 运行时协议 crate 与 C FFI 层零 `std` / `alloc` / 堆分配，所有缓冲区、I/O 映像、连接表与扫描表均通过 `const` 泛型或调用方静态存储区在编译期定容；`devicenet-eds` 以零堆 `core::fmt::Write` 为主 API（默认启用可选 `alloc` 特性提供 `String` 便捷函数）。
- **同步非阻塞驱动模型：** 所有节点统一实现 `devicenet_core::Node`，由单调毫秒时钟（`on_time` / `next_deadline`）、接收帧背压（`on_frame -> Result<(), ReceiveBusy>`）与 token 化发送完成协议（`pending_tx` / `complete_tx`）驱动。
- **按需裁剪与完整规范基线：** 默认仅开启 **Group 2 Only 从机 + Poll**；UCMM、其余预定义 I/O 模式、诊断计数、`Multiple_Service_Packet`、自定义扩展、MFC/EMFC profile 与主站均可通过 Cargo feature 在编译与链接期彻底裁剪。完整 Rust API 与对象矩阵见 `cargo doc --workspace --no-deps --all-features`，CT31.5-DN 机器可读证据目录见 [ct31_5_emfc_catalog.json](docs/ct31_5_emfc_catalog.json)。

---

## 工作区架构（8-Crate Map）

```text
                devicenet-core  (#![no_std], #![forbid(unsafe_code)])
               /       |        \
              v        v         v
devicenet-device   cip-semiconductor-objects   devicenet-host
                       |        \                 /
          +------------+         +--> devicenet-eds (core::fmt::Write + opt alloc)
          v                                      /
  devicenet-mfc & devicenet-emfc                /
           \           |                       /
            v          v                      v
             devicenet-ffi  (#![no_std], #![deny(unsafe_op_in_unsafe_fn)])
```

| Crate | 约束 | 定位与核心能力 |
| --- | --- | --- |
| [`devicenet-core`](crates/devicenet-core/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | `MacId`、`BaudRate`、经典 CAN 帧、`protocol::can_id` 统一编解码、`Node` 同步契约（`TxToken` / `PendingTx` / `TxOutcome` / `TxCompletion` / `TxSlot`）、`CipError` / `ExplicitError`、`ResetKind`、CIP Class 服务（`ClassServer` / `AttributeServer` / `AssemblyBackend`）与静态对象字典（`ClassDictionary` / `StaticDictionary` / `ExtendedDictionary` / `DeclaredDictionary` / `RoutedDictionary`）、短格式路径与 packed / padded EPATH 编解码（`MessageBodyFormat` / `encode_padded_epath`）、`NetworkAccess`、`UcmmResponder` + `UcmmBodyFormats`、`Identity` 及显式/I/O 分片引擎（`ExplicitFragmentEngine`、`IoFragmenter`、`IoReassembly`）。 |
| [`devicenet-device`](crates/devicenet-device/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | 通用从机 `Device<D, S, EXP_CAP, IO_CAP>`（默认 `EXP_CAP = 64, IO_CAP = 16`，支持 `init_in_place`）、基础对象（`0x01` Identity 含 Type 0/1 复位、`0x02` Message Router 含 `Object_list` 原地排序及可选 `0x0A` `Multiple_Service_Packet`、`0x03` DeviceNet 含 MAC/波特率/BOI/Bus-Off 计数/硬件拨码 `6..=9`、`0x05` Connection、`0x2B` Acknowledge Handler）、`SwitchConfig` / `IndicatorStatus`、可选零堆饱和诊断计数 `DeviceDiagnostics`、模块化预定义连接集（Poll / Bit-Strobe / Multicast Poll / COS / Cyclic）与独立双显式分片端口（Predefined Instance 1 + UCMM Instance 6）。 |
| [`cip-semiconductor-objects`](crates/cip-semiconductor-objects/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | 半导体流控标准对象层（CIP Vol. 1 §5A-35..§5A-39）：`SemiconductorDevice` 契约、`DeviceCapabilities`、`FlowControllerProfile<D, SENSORS>`（Assembly `0x04` 含 Class `0` / `Size` / 厂商 Assembly `100..=199`）、`NumericState`（默认 `INT` 含可选 NV 持久化与一致性 `Exception_Status`）、标准 S 系列对象（`0x30..=0x34`）及可选 `host-codec` 编解码。完整对象与条件项矩阵见其 crate rustdoc。 |
| [`devicenet-mfc`](crates/devicenet-mfc/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | MFC（Device Type `0x1A`，`SENSOR_INSTANCES = 1`，Assembly `{2, 6, 7, 8, 14, 18, 19, 20}`）薄封装：`Mfc` / `MfcDevice`（默认 `EXP_CAP = 64, IO_CAP = 32`，默认 Poll 映射输入 `2` / 输出 `7`）、`identity()` 与异常位定义。 |
| [`devicenet-emfc`](crates/devicenet-emfc/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | EMFC（Device Type `0x27`，`SENSOR_INSTANCES = 3`，含上游压力/温度 Assembly `{21, 23}` 及 S-Gas Calibration `0x34`）薄封装：`Emfc` / `EmfcDevice`（默认 `EXP_CAP = 64, IO_CAP = 32`，默认 Poll 映射输入 `2` / 输出 `7`）、`identity()` 与异常位定义。 |
| [`devicenet-host`](crates/devicenet-host/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | `HostPing`（Node Ping）、`Group2Admission`、内置显式与 Poll I/O 分片的 `Group2Client<EXP_CAP, IO_CAP>` 与 `UcmmClient<EXP_CAP>`、`Group2Proxy<T, EXP_CAP>`，以及多节点调度 `Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>`（支持 `init_in_place`、`PeerConfig::new`、token 化 TX 完成与释放后立即重分配）。 |
| [`devicenet-eds`](crates/devicenet-eds/src/lib.rs) | `#![no_std]` `#![forbid(unsafe_code)]` | 单一事实源 `.eds`（DeviceNet Vol. 3 Ch. 7）与 CT31.5-DN `.stc` 基线生成器。直接从 `Identity`、`BaudRate`、`DeviceCapabilities`、`VendorAssemblySpec`、厂商类（`0x64..=0xC7` 或 `0x300..=0x4FF`）、厂商参数（`VendorParam` + `ParamAccess`）与 `MultipleServiceSupport` 推导元数据；主 API 为零堆 `write_eds` / `write_stc_baseline`（`core::fmt::Write`），默认 `alloc` 特性提供 `generate_eds` / `generate_stc_baseline`。 |
| [`devicenet-ffi`](crates/devicenet-ffi/src/lib.rs) | `#![no_std]` `#![deny(unsafe_op_in_unsafe_fn)]` | 零堆 C99/C11/C++17 静态库与 **7 个全自动 `cbindgen` 头文件**：单块 8 字节对齐 `dn_device_storage_t`（`4096 B`）、单一受审 `slot::FfiSlot` 防重入状态机、统一自定义 CIP 类/属性/Assembly 扩展 API、MFC/EMFC 钩子表、可选诊断计数及紧凑 `dn_host_*` / `dn_group2_*` / `dn_ucmm_*` / `dn_scanner_*` 主站接口。完整 FFI 契约见其 crate rustdoc。 |

---

## CIP Class 架构

从站、本地主站和半导体 Profile 各自声明静态 [`class_set!`](crates/devicenet-core/src/classes/registry.rs)。同一个注册表决定显式服务的路由、实例查询和 Message Router 的 `Object_list`。编译器在绑定上下文时检查重复 Class ID。类服务处理实例 0，实例服务处理非零实例。缺失实例、停用类和未注册类有不同的路由结果，服务失败后不会再尝试其他处理器。

| 实现位置 | 职责 |
| --- | --- |
| [基础对象](crates/devicenet-device/src/builtin_objects.rs) | `0x01/02/03/05/2B` 分别处理身份、消息路由、网络配置、连接、确认。普通请求与 MSP 子请求共享类入口，保留请求端口和待生效动作。 |
| [主站本地对象](crates/devicenet-host/src/local/objects.rs) | 处理外部节点发往主站的 `0x01/02/03/05` 请求，读取本地 UCMM 状态。 |
| [Assembly](crates/devicenet-core/src/classes/assembly.rs) | `AssemblyClass<B>` 通过 `B: AssemblyBackend<C>` 访问已解析的实例。通用 C 从站和 MFC/EMFC 共用一套服务。 |
| [S 系列](crates/cip-semiconductor-objects/src/standard/mod.rs) | 每个类定义服务、实例和属性访问规则。Profile 持有应用与 `NumericState`，统一管理数值类型、I/O 互斥和 NV 回滚。 |
| [对象字典](crates/devicenet-core/src/dictionary.rs) | `ExtendedDictionary` 组合应用和扩展，保留标准服务优先级与动态查询错误。 |
| [I/O 映射](crates/devicenet-core/src/io.rs) | `IoAssemblyPair::try_resolve` 仅查询已选择的端点。`PredefinedConnection::resolve_mapping` 统一检查显式连接和 Bit-Strobe 长度。 |
| [主站索引](crates/devicenet-host/src/mac_index.rs) | `Scanner` 和 `HostPing` 用 64 项 MAC 索引定位已有槽位。地址 0 和 63 都是有效键。节点完成释放后才可复用。 |
| [主站通道](crates/devicenet-host/src/io/routes.rs) | `IoScanner` 按 MAC 和 Group 1 消息 ID 查找通道。配置、输出和 ACK 长度保存在原槽位，重连时仍按槽位顺序配置。 |
| [C 接口字典](crates/devicenet-ffi/src/device/dictionary.rs) | 枚举保存当前 Profile，按编译特性静态分发，C 调用方继续使用原有的定容存储和函数签名。 |

接入多个共享应用状态的显式服务时，为每类实现 `ClassServer<C>`，对使用公共单属性服务的类实现 `AttributeServer<C>`。用 `type Objects = class_set!(Sensor, Diagnostic);` 声明类型，再把 `Objects::bind(context)` 作为 `Device::new` 的字典参数。需要处理 I/O 生命周期时，可直接实现 `ObjectDictionary` 并调用 `Objects::route`。独立持有状态的旧式 `CipClass` 仍可通过 `StaticDictionary::with` 注册。可编译示例见 [class_servers.rs](crates/devicenet-core/tests/class_servers.rs)。

### 标准条款与实现行为

[协议逐项核对与修复记录](docs/conformance/README.md)覆盖 CAN 与入网、显式分片、预定义连接、主站、从站、基础对象、流控装配、半导体对象、EDS/STC 和 C 接口。各表给出标准章节、代码、回归函数和验证边界。对实物拨码、指示灯、真实断电和通信时序另列验收项目。

下表按 CIP Vol. 1 Ed. 3.37 和 DeviceNet Vol. 3 Ed. 1.16 列出会影响报文或设备状态的规则。文末的[回归入口](#3-条款与软件回归验证入口)可用于复测。

| 范围 | 条款 | 实现行为 |
| --- | --- | --- |
| 身份与入网 | Vol. 1 §§5A-2.3.1、5A-2.7、C-2.1.2 | 实例 1 校验厂商号、设备类型、产品代码、主次版本和序列号。产品名在总线上用 ISO-8859-1 编码。重大不可恢复故障下拒绝 Identity Reset。 |
| 入网与配置 | Vol. 3 §§2-3、5-4.2.1–4 | 软件寻址的出厂值为 MAC ID 63、125 kbit/s。Type 1 复位按有效硬件拨码或软件出厂值入网。软件写入波特率后可立即读回选定值，复位后总线才使用新值。拨码采样范围为 0–99 和 0–9。 |
| 显式分片 | Vol. 3 表 2-9.6、§2-10.2 | 溢出后对同一路由的重复分片重发负 ACK。首片连续两次等待 ACK 超时后，可重发同一请求、尝试单帧交换或重建连接。重建后调用 `ExplicitExchange::reset`。 |
| 预定义连接 | Vol. 3 §§3-5.2、3-8、3-13 | Poll 可与 COS 或 Cyclic 一起分配，也可先分配 Poll 再加事件连接。已有事件连接后单独申请 Poll 会收到 `0x02/0x04`。COS 与 Cyclic 互斥。 |
| 组播恢复 | Vol. 3 §3-12.3 | 托管主站失去组播地址提供者时，重选同组有效成员并改写消费 ID。恢复时先发空闲命令，应用需再次写入该组的输出。独立 `IoScanner` 暂停旧地址，由调用方重配。 |
| 超时与确认 | Vol. 1 §§3-4、5A-31.6.3 | ACK 重试只重启确认定时器。生产禁止时间（PIT）到期后，COS 优先发送新数据。配置阶段的 EPR 请求也按协商的报文格式分片。 |
| 对象路径与数据 | Vol. 1 §§3-4.5.13–16、5A-5.3、C-1.4.2、C-1.5 | Connection 的属性 14、16 使用 Packed EPATH，MSP 使用 Padded EPATH。支持类路径和能用 `u16` 表示的 32 位实例或连接点。Assembly 连接点等价于实例的 Data 属性，静态映像长度须与 Size 一致。 |
| 多服务报文 | Vol. 1 §A-4.10.1、表 A-4.18，Vol. 3 §2-7.3.4 | 先为每个子服务预留 4 字节响应头。空间不足时整包返回 `0x11`，不执行写入。预留成功后逐项执行，单项过大记 `0x11` 并继续，整包返回 `0x1E`。本地输出保留逐项结果，总线上按 DeviceNet 错误响应格式回复。 |
| 连接关闭 | Vol. 1 §§A-4.9、A-4.10，Vol. 3 §§2-9.3、3-5.4 | Delete 的目标必须是实例。MSP 释放自身连接时只保留当前响应的 ACK 路由，处理最后的确认、负确认或重试超时后释放。 |
| 主站配置 | Vol. 3 图 3-5.2、§3-5.2 | 校验 Allocate、Release、心跳和配置响应长度。用 `Scanner::negotiated_epr_ms` 查询协商值。非零输入看门狗不大于实际 COS/Cyclic 周期时返回 `WatchdogConflict`，不自动延长用户的超时上限。 |
| ACK Handler | Vol. 1 §5A-31.3、表 5A-31.7 | 停止、释放或删除连接后保留确认定时器和重试上限。整机复位恢复默认的 16 ms 和 1 次。 |
| MFC / EMFC | Vol. 1 表 6-29.1、6-29.6、6-39.1、6-39.6，附录 D | 标准控制器包含传感器、执行器、控制器及 INT、REAL 必选装配。EMFC 至少提供一个气体校准实例。SCCM 编码为 `0x1400`，SLM 为 `0x1401`。上游读数缺失时报告资源不可用。 |
| 设备描述 | Vol. 3 表 6-2.1、§7-6，Vol. 1 §7-3.5 | EDS/STC 校验标准控制器必选能力、显式连接和至少一种 I/O。Bit-Strobe 每节点消费 1 bit。STC 的在线测试地址与速率独立于出厂值。EDS 的 `HomeURL` 限定为 `http`、`ftp` 或 `file`。 |

实现 [`NonvolatileStore::load`](crates/devicenet-device/src/persistence.rs) 时，用 `Ok(None)` 表示键不存在，用 `Err` 表示读取失败。硬件拨码同步遇到读取错误时保留原存储内容。网络模式下，软件寻址和波特率写入需要绑定存储，未绑定时合法写入返回 `0x0E`。`Local` 模式可在内存中演练这两项配置。

软件寻址下，Type 1 复位清除存储后显式保存出厂 MAC ID 和波特率，后端须支持写入这两个键。未被覆盖的有效拨码优先。单轴固定配置可用 `MacSwitchMode::Fixed` 或 `BaudSwitchMode::Fixed`。若显式指定软件方式而当前读数是有效硬件挡位，该轴视为由设置禁用，拨码仍可读。重复写入相同地址时保留在线连接，仅在存储内容有变化或键缺失时写入。已确认的线上复位无法撤回应答，存储故障测试应同时覆盖本地 `reset_with` 及冷启动重建。

半导体对象的可选状态和数值存储钩子用 `AttributeNotSupported` 表示没有实现。后端返回 `ResourceUnavailable` 时操作失败。没有状态读取钩子的应用使用最近一次成功的 Supervisor 状态迁移，Abort 后禁止输出。应用自身能改变状态时，应提供实时状态读取钩子。

EDS 的标量参数类型由默认 I/O 装配决定。更换映射后请重新生成描述文件，在线切换时读取对象的 `Data_Type`。连续的流量校准实例可用 `with_gas_calibration_slots(n)`。稀疏实例使用 `with_gas_calibrations(&entries)` 传入实际编号和适用传感器。EDS 按传感器列出可选值。CT31.5 的压力和温度传感器共用一个 STC 子类块，该块仅列出共同值 0，气体对象块列出所有实际实例。

设备端用 `ObjectDictionary::connection_timed_out` 接收连接实例号和看门狗动作。C 应用可调用 `dn_device_take_timeout` 读取实例 1–6 各自最后一次超时事件。读取后清除该实例的记录，同一实例未读的旧事件会被新事件覆盖。主站可调用 `dn_scanner_epr_ms` 查询协商周期。当实例 4 的实际周期与输入看门狗冲突时，返回 `DN_WATCHDOG_CONFLICT` 和被拒绝的周期。

主站断链时保留通道配置、普通输出映像和 ACK 数据。链路整体中断会清空共享 Bit-Strobe 位图，恢复后通过 `write_bit_strobe` 写入有效位图。

注册设备前可调用 `Identity::validate`。产品代码、序列号和次版本都必须非零，主版本为 1–127，厂商号须符合表 5A-2.4 的用途划分。推荐使用 `Device::try_new` 立即取得配置错误。使用 `Device::new` 或 `init_in_place` 时，非法身份会让网络模式停留在 `AwaitingIdentity`。主站使用 `Scanner::try_start_network` 检查入网字段。仅提供网络身份时，读取尚未配置的完整产品字段返回 `0x02`。

### 阅读与验证 Rustdoc

用 `cargo doc --workspace --no-deps --all-features --locked` 生成完整 API 文档。打开 `target/doc/devicenet_core/index.html` 后，可以从侧栏切换到其他 crate。各类文档中的示例也会随 `cargo test --workspace --doc --all-features --locked` 执行。

| 接入任务 | 推荐阅读顺序 |
| --- | --- |
| 实现自定义类 | `devicenet_core::ClassServer` → `AttributeServer` → `class_set!` → `ClassDictionary::new` |
| 接入硬件 I/O | `devicenet_core::classes::AssemblyBackend` → `IoAssemblyMap` → `devicenet_device::Device::init_in_place` |
| 构建流控设备 | `cip_semiconductor_objects::SemiconductorDevice` → `devicenet_mfc::Mfc` 或 `devicenet_emfc::Emfc` → `devicenet_eds::DeviceDescriptor` |
| 调度主站收发 | `devicenet_host::scanner::Scanner` → `configure_io` → `devicenet_core::Node` |
| 从 C 调用 | `devicenet_ffi` 的存储与回调契约 → 对应入口的 `Safety` 段落 → [C 示例](crates/devicenet-ffi/examples) |

## Rust 接入指南

- **通用从机与对象扩展：** 使用 `DeviceConfig::new(mac, identity)` 与 `Device::<D, S, EXP_CAP, IO_CAP>::new`（或零栈拷贝的 `Device::init_in_place`）构建从机。`ObjectDictionary::dispatch` 与 `Device::dispatch` 统一返回 `Result<usize, ExplicitError>`；应用可通过 `CipClass` + `StaticDictionary::with` 注册新类，或利用 `ExtendedDictionary` / `DeclaredDictionary` 与 `ObjectDictionary::claims_extension` 为内置对象（`0x01..=0x05`, `0x2B`）及半导体对象（`0x30..=0x34`）声明自定义属性（使用 `classes::is_vendor_attribute` 校验编号）。`EXP_CAP`（`7..=65535`，默认 `64`）决定在线显式缓冲容量和 Connection 属性 `7`/`8`，本地 `dispatch` 按调用方传入的输出切片限制响应长度；`IO_CAP`（`16..=255`，通用 `Device` 默认 `16`，`MfcDevice`/`EmfcDevice` 默认 `32`）参数化预定义 I/O 过程映像容量。
- **可选 `Multiple_Service_Packet` 与 `DeviceDiagnostics`：**
  - 开启 `devicenet-device` 的 `multiple-service-packet` 特性后，Message Router `0x02/1` 支持 CIP Vol. 1 §A-4.10 `Multiple_Service_Packet`（`0x0A`），子服务失败时返回 `CipError::EmbeddedServiceError`（`0x1E`）并正确传播线缆 `Reset` / `ChangeMac` 延迟动作；关闭时返回 `ServiceNotSupported` 且不链接任何 MSP 代码。
  - 开启 `diagnostics` 特性后，`Device::diagnostics()`（返回 `#[non_exhaustive]` `DeviceDiagnostics`）与 `Device::reset_diagnostics()` 提供零堆饱和计数（收发帧、忙丢帧、`>0x7F` / 畸形 I/O / 非在线静默丢弃、显式与 I/O 分片错误/重试、Bus-Off 事件）；关闭时省去 40 B 状态与全部计数代码。
- **MFC / EMFC Profile：** 实现 `SemiconductorDevice`（`capabilities()`、`product_name()`、原子 `int_inputs()` / `apply_int_outputs()`、`real_inputs()` / `apply_real_outputs()`、`read_standard()` / `write_standard()`、`visit_gas_calibrations()`、Supervisor、`calibrate_sensor()`、`reset_application(ResetKind)` 及可选厂商 Assembly `100..=199`），由 `MfcDevice` 或 `EmfcDevice` 自动保证多帧输入快照防撕裂、输出校验、INT/REAL 互斥锁定与 S 系列属性路由。[REAL 生命周期测试](crates/devicenet-emfc/tests/real_profile.rs) · [MFC 执行器测试](crates/devicenet-mfc/tests/actuator.rs)
- **传输模式、COS 采样与双显式端口：** `DeviceMode` 在已编译模式中选择 `Local`、`Group2Only` 或 `Ucmm`；`Ucmm` 原生包含预定义连接集及相互独立的 Instance 1 / Instance 6 显式分片引擎，动态短格式通过类型安全 `UcmmBodyFormats` 配置。通过 `DeviceConfig::with_cos_sample_period_ms(0)` 可关闭周期采样，由应用主动调用 `Device::notify_cos_dirty()` 触发 COS。[命令与组播测试](crates/devicenet-device/tests/predefined_commands.rs) · [UCMM 格式测试](crates/devicenet-device/tests/ucmm_formats.rs)
- **主站与多节点扫描器：** `Scanner<N, C, EXP_CAP, IO_CAP, T, ACK_CAP>`（推荐 `Scanner::init_in_place`，配合 `PeerConfig::new(retry_ms, heartbeat_ms)`）解耦显式与 I/O 容量；单连接场景可直接使用内置分片的 `Group2Client`、`UcmmClient` 或 `HostPing`。[混合节点测试](crates/devicenet-host/tests/scanner_mixed.rs) · [主站显式分片测试](crates/devicenet-host/tests/scanner_explicit.rs)
- **EDS / CT31.5 STC 生成：** 使用 `devicenet_eds::DeviceDescriptor`（支持 `with_vendor_classes`、`with_vendor_params` + `ParamAccess::{ReadOnly, ReadWrite}`、`with_multiple_service_packet(MultipleServiceSupport)`）调用 `write_eds` / `write_stc_baseline`（零堆）或 `generate_eds` / `generate_stc_baseline`（`alloc`），自动校验非法字符、Assembly 长度、拨码属性与 `0x33` Attr 8/9 留空等一致性规则。[EDS/STC 回归测试](crates/devicenet-eds/tests/generation.rs)
- **驱动契约与抗畸形测试：** 单调毫秒驱动 `on_time` / `next_deadline`；`on_frame` 返回 `Err(ReceiveBusy)` 时保留原帧并在 TX 推进后重试；发送完成使用 `Node::pending_tx` + `Node::complete_tx(token, TxOutcome)` 防止复位/bus-off 后旧令牌误确认。协议解码与设备状态机均覆盖确定性 xorshift64* 畸形帧对抗测试。[核心对抗测试](crates/devicenet-core/tests/adversarial_frames.rs) · [设备对抗测试](crates/devicenet-device/tests/adversarial_device.rs)

---

## C99 / C11 / C++17 SDK 指南

`devicenet-ffi` 通过 `scripts/gen-headers.ps1`（`cbindgen` CLI）单源生成全部 **7 个头文件**（零手写 ABI 偏移漂移），全部结构体与 `extern "C"` 签名均使用定宽整数 `typedef`（无裸 C `enum` 字段或参数），在 x86_64、Cortex-M0、Cortex-M4F 及 ArmClang `-fshort-enums` 下 ABI 完全一致。

### 1. 头文件清单与编译宏

| 头文件 | 作用与自动包含条件 |
| --- | --- |
| [`devicenet.h`](crates/devicenet-ffi/include/devicenet.h) | 主入口：核心协议类型、版本查询（`dn_stack_version()` / `dn_stack_version_len()`）、从机生命周期、NV/复位钩子、硬件拨码与指示灯、BOI、统一自定义扩展 API（类/属性/Assembly）与诊断计数。自动包含 `devicenet_cip.h`；定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC` 时自动包含 `devicenet_profiles.h`；定义 `DN_ENABLE_HOST` 时自动包含 `devicenet_host.h`；纯主站构建定义 `DN_HOST_ONLY`；裁剪自定义扩展或诊断时可定义 `DN_DISABLE_CUSTOM_OBJECTS` / `DN_DISABLE_DIAGNOSTICS`。 |
| [`devicenet_profiles.h`](crates/devicenet-ffi/include/devicenet_profiles.h) | MFC（`0x1A`）与 EMFC（`0x27`）应用钩子表（`dn_mfc_hooks_t`、`dn_emfc_hooks_t`、`dn_profile_caps_t`）、紧凑标签联合 `dn_standard_value_t`、S-Gas Calibration 流式遍历回调（`visit_gas_calibrations`）、传感器校准（`dn_sensor_calibration_t`）及 `dn_mfc_init` / `dn_emfc_init`。自动包含 `devicenet_semiconductor.h` 与对应设备头文件。 |
| [`devicenet_host.h`](crates/devicenet-ffi/include/devicenet_host.h) | Node Ping（`dn_host_*`，`512 B`）、独立 Group 2 客户端（`dn_group2_*`，`1024 B`，内置 `64 B` 显式 / `255 B` Poll 分片）、独立 UCMM 客户端（`dn_ucmm_*`，`512 B`，`64 B` 显式分片，共享 `dn_session_result_t`）及多节点 Scanner + Group 2 Proxy（`dn_scanner_*`，`4` 从机 / `8` 通道 / `128 B` 显式 / `32 B` I/O / `16 B` ACK，`10240 B`）。 |
| [`devicenet_cip.h`](crates/devicenet-ffi/include/devicenet_cip.h) | CIP Vol. 1 & DeviceNet Vol. 3 标准类 ID、服务码、通用/附加状态码、数据类型、分配选择位（`DN_DN_ALLOC_*`）、Reset 类型、BOI 与对象 `0x01..=0x05` / `0x2B` 属性常量（可独立 `#include`）。 |
| [`devicenet_semiconductor.h`](crates/devicenet-ffi/include/devicenet_semiconductor.h) | CIP Vol. 1 §5A-35..§5A-39 S 系列对象（`0x30..=0x34`）类 ID、服务、属性、状态/异常位掩码、执行器 Override 与工程单位分组（可独立 `#include`）。 |
| [`devicenet_mfc.h`](crates/devicenet-ffi/include/devicenet_mfc.h) | MFC（`0x1A`，CIP Vol. 1 §6-29）设备类型、实例计数、Assembly ID/长度与异常位常量（可独立 `#include`）。 |
| [`devicenet_emfc.h`](crates/devicenet-ffi/include/devicenet_emfc.h) | EMFC（`0x27`，CIP Vol. 1 §6-39）设备类型、3 路传感器实例、Assembly ID/长度、异常位与保留位掩码（可独立 `#include`）。 |

### 2. 生命周期、内存与防重入契约

1. **单块静态 8 字节对齐存储：** 所有 5 类存储对象（`dn_device_storage_t` `4096 B` / `DN_EXPLICIT_CAPACITY = 64` / `DN_IO_CAPACITY = 255`，以及 `dn_host_storage_t` `512 B`、`dn_group2_storage_t` `1024 B`、`dn_ucmm_storage_t` `512 B`、`dn_scanner_storage_t` `10240 B`）均以 `uint64_t words[]` 保证 8 字节自然对齐。首次使用前必须用 `DN_STORAGE_INIT` 清零、存活期内保持地址不变，并由调用方外部串行化全部访问（含 ISR）。
2. **防重入与槽位隔离：** `slot::FfiSlot` 在任意同步回调内对同一实例重入调用安全返回 `DN_BUSY`（`-4`），跨句柄类型误传或未初始化调用返回 `DN_STATE`（`-3`）。回调函数不得 unwind 或 `longjmp`。
3. **钩子按值拷贝与前置时机：** `dn_{device,mfc,emfc}_init`、`dn_device_set_hooks`、`dn_device_set_custom_classes`、`dn_device_set_custom_attributes`、`dn_device_set_assemblies` 均将函数指针、`ctx` 与描述符表按值拷贝进槽位。NV 回调（`nv_load` + `nv_save`）须成对提供且仅可绑定一次（须在 `Online` / `Fault` 及任何 `0x03/1/3` 访问前）；`dn_device_set_product_name` 接收 UTF-8 字符串及字节数，最多 64 个输入字节。产品名必须含 1–32 个可表示为 Latin-1 的字符。
4. **统一驱动与诊断：** 全部 5 类句柄统一使用 `dn_*_pending_tx(s, &frame, &token)` + `dn_*_tx_complete(s, token, sent)`。从机另提供 `dn_device_boi`、`dn_device_indicator_status`、`dn_device_update_hardware_switches`、`dn_device_mac_id`、`dn_device_baud_rate`、`dn_device_pending_baud_rate`，以及在启用 `diagnostics` 特性时提供 `dn_device_diagnostics` / `dn_device_reset_diagnostics`。

### 3. 统一自定义扩展 API（`class` / `attribute` / `assembly`）

在 `Online` 前，`devicenet.h` 为通用从机（`dn_device_init`）、MFC（`dn_mfc_init`）与 EMFC（`dn_emfc_init`）提供**完全一致**的三类扩展入口（需启用 Cargo 特性 `custom-objects`；传入全零结构 `{0}` 可清除对应注册）：

| 扩展维度 | C API 与结构 | 容量与校验规则 |
| --- | --- | --- |
| **自定义 CIP 类** | `dn_device_set_custom_classes(dev, &hooks)` (`dn_custom_class_hooks_t` + `dn_custom_dispatch_fn`) | 最多 `DN_MAX_CUSTOM_CLASSES = 8` 个互异类 ID。限 `0x64..=0xC7` 或 `0x300..=0x4FF`。自动并入 `0x02/1/1` `Object_list`，支持普通显式请求与 `Multiple_Service_Packet`（`0x0A`）子请求，并可返回可选附加状态码。 |
| **自定义 CIP 属性** | `dn_device_set_custom_attributes(dev, &hooks)` (`dn_custom_attr_spec_t` + `dn_custom_attr_hooks_t` + `read_attr` / `write_attr`) | 最多 `DN_MAX_CUSTOM_ATTRS = 16` 条描述符：`{ class_id, instance_id /* 0 = 匹配该类任意已存在非零实例 */, attr_id, access /* DN_ATTR_ACCESS_RO=0, DN_ATTR_ACCESS_RW=1 */ }`。同时支持内置类（`0x01..=0x05`, `0x2B`）与 S 系列类（`0x30..=0x34`，如 `0x31` Attr `110`）。属性 ID 限 `0x64..=0xC7`、`0x300..=0x4FF` 或 `0x900..=0xCFF`。拒绝零类号、重复或通配/精确重叠、缺失回调；`RO` 属性由 Rust 自动拦截 `Set_Attribute_Single` 返回 `0x0E`（不调用 C）；通配规则命中不存在实例时正常回落 `0x16`。 |
| **统一 Assembly (`0x04`)** | `dn_device_set_assemblies(dev, &hooks)` (`dn_assembly_spec_t` + `dn_assembly_hooks_t` + `read_assembly` / `write_assembly`) | 最多 `DN_MAX_CUSTOM_ASSEMBLIES = 8` 个描述符：`{ instance_id, direction (DN_IO_DIR_INPUT/OUTPUT), byte_len (1..=DN_IO_CAPACITY) }`。通用从机接受 `1..=209` 或 `240..=65535` 并自动宣告 `0x04` 启用预定义 I/O；MFC/EMFC 自动校验厂商范围 `100..=199` 并无缝接入 `FlowControllerProfile`（绑定任一受影响 Assembly 前注册）。 |

### 4. 错误码速查（`dn_status_t`）

- **通用状态（`0..-6`）：** `DN_OK (0)`、`DN_EMPTY (-1)`、`DN_INVALID (-2)`、`DN_STATE (-3)`、`DN_BUSY (-4)`、`DN_TOO_SMALL (-5)`、`DN_CONFLICT (-6)`。
- **Node Ping / Scanner 表项（`-16..-18`）：** `DN_HOST_DUPLICATE (-16)`、`DN_HOST_FULL (-17)`、`DN_HOST_UNKNOWN (-18)`。
- **客户端 / 会话 / Scanner 错误（`-32..-46`）：** `DN_COMPETING_CONTROLLER (-32)`、`DN_GROUP2_UCMM_CAPABLE (-33)`、`DN_GROUP2_OPEN_REJECTED (-34)`、`DN_GROUP2_UNEXPECTED_RESPONSE (-35)`、`DN_GROUP2_CLOSE_UNCONFIRMED (-36)`、`DN_POLL_NOT_CONFIGURED (-37)`、`DN_UNSUPPORTED_FORMAT (-38)`、`DN_FRAGMENTED_RESPONSE (-39)`、`DN_MALFORMED_RESPONSE (-40)`、`DN_TIMEOUT (-41)`、`DN_LINK_LOST (-42)`、`DN_REMOTE_ERROR (-43)`、`DN_TOO_LARGE (-44)`、`DN_FRAGMENT_REJECTED (-45)`、`DN_WATCHDOG_CONFLICT (-46)`。
- **CIP 通用状态（`dn_cip_status_t`，`0x00..=0xFF`）：** 应用回调返回 `DN_CIP_STATUS_SUCCESS (0x00)` 或任意非零 CIP 通用状态（`0x01..=0xFF`），正值直接透传为 `dn_status_t` 或线缆 CIP Error Response。

### 5. 构建与链接命令

```powershell
# Windows x64（全特性静态库 + clang/lld 链接）
cargo rustc --locked -p devicenet-ffi --release --all-features --crate-type staticlib -- --cfg devicenet_staticlib
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC -DDN_ENABLE_HOST -fuse-ld=lld <app.c> target/release/devicenet_ffi.lib -o app.exe

# Cortex-M4F（thumbv7em-none-eabihf）：按需裁剪 EMFC 生产配置（如 h06 固件）
cargo rustc --locked -p devicenet-ffi --release --no-default-features --features "group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics" --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib

# Cortex-M4F（thumbv7em-none-eabihf）：仅独立 Host / Scanner（配合 -DDN_HOST_ONLY）
cargo rustc --locked -p devicenet-ffi --release --no-default-features --features host --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib

# Cortex-M4F 裸机硬浮点静态链接与零堆核验
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_EMFC --target=thumbv7em-none-eabihf -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard -fshort-enums -ffreestanding -fno-builtin -Os -c <app.c> -o app.o
ld.lld --gc-sections --no-undefined --entry=main app.o target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a -o app.elf
llvm-nm --defined-only app.elf
llvm-size -A app.elf
```

---

## 编译期与链接期特性裁剪（Feature Trimming）

### 1. Cargo Feature 矩阵

| Crate | 默认特性 | 可选加性特性 |
| --- | --- | --- |
| `devicenet-device` | `["group2-only", "poll"]` | `group2-only`, `poll`, `ucmm`, `bit-strobe`, `multicast-poll`, `cos`, `cyclic`, `diagnostics`, `multiple-service-packet` |
| `devicenet-ffi` | `["group2-only", "poll"]` | `device`, `group2-only`, `poll`, `ucmm`, `bit-strobe`, `multicast-poll`, `cos`, `cyclic`, `diagnostics`, `multiple-service-packet`, `custom-objects`, `mfc`, `emfc`, `host` |
| `cip-semiconductor-objects` / `devicenet-mfc` / `devicenet-emfc` | `[]` | `host-codec`（主站侧 INT/REAL Assembly 编解码） |
| `devicenet-eds` | `["alloc"]` | `alloc`（关闭后仅依赖 `core::fmt::Write`，零堆） |

根 [`Cargo.toml`](Cargo.toml) 的 `[profile.release]` 采用 `opt-level = "s"`、`lto = "fat"`、`codegen-units = 1`、`panic = "abort"`，并配合 `devicenet-core` 的有序去重 `write_object_list_bounded` 彻底消除 `core::slice::sort` 体积开销；刻意不使用 `opt-level = "z"`，以避免 LLVM 在 Cortex-M0（`thumbv6m-none-eabi`）生成 `compiler_builtins` 缺失的 `__aeabi_u{read,write}*` 符号。

### 2. 实测裸机链接裁剪矩阵（`llvm-size`，单位：字节）

以下数据使用 `rustc 1.99.0-nightly (7608eb7b0)` 和仓库的 release 配置测得。静态 RAM 为 `data + bss`，不包含运行时栈。Class 2 分片命令优先复用 I/O 映像的空闲前缀。空间重叠时，短侧不超过 32 字节可用小缓冲区，最坏情况下仍需 `IO_CAP` 字节暂存。

全部配置均由 `pwsh -File scripts/test-ffi.ps1 -CortexM0` 自动构建裸机 ELF，并通过 `llvm-nm --defined-only -C` 强制校验：**零堆分配符号**、**零 `core::slice::sort` 排序膨胀符号**、**零未启用特性残留符号**（如关闭 `ucmm` / `cos` / `bit-strobe` / `multicast-poll` / `mfc` / `emfc` / `host` / `diagnostics` / `multiple-service-packet` / `custom-objects` 时对应符号物理不可见）。

| Target | Profile | Cargo Features | `text` (Flash) | `data` (RAM) | `bss` (RAM) | Total |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| `thumbv6m-none-eabi` (Cortex-M0) | `minimal` | `group2-only,poll` | 22,360 | 0 | 4,100 | 26,460 |
| `thumbv6m-none-eabi` (Cortex-M0) | `mfc` | `group2-only,poll,mfc` | 47,420 | 0 | 4,100 | 51,520 |
| `thumbv6m-none-eabi` (Cortex-M0) | `emfc` | `group2-only,poll,emfc` | 47,682 | 0 | 4,100 | 51,782 |
| `thumbv6m-none-eabi` (Cortex-M0) | `h06-emfc` | `group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics` | 57,670 | 0 | 4,100 | 61,770 |
| `thumbv6m-none-eabi` (Cortex-M0) | `host` | `host` | 66,337 | 0 | 10,244 | 76,581 |
| `thumbv6m-none-eabi` (Cortex-M0) | `all-features` | `--all-features` | 145,478 | 0 | 18,440 | 163,918 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `minimal` | `group2-only,poll` | 21,410 | 0 | 4,100 | 25,510 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `mfc` | `group2-only,poll,mfc` | 45,020 | 0 | 4,100 | 49,120 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `emfc` | `group2-only,poll,emfc` | 45,478 | 0 | 4,100 | 49,578 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `h06-emfc` | `group2-only,poll,emfc,custom-objects,multiple-service-packet,diagnostics` | 54,490 | 0 | 4,100 | 58,590 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `host` | `host` | 62,087 | 0 | 10,244 | 72,331 |
| `thumbv7em-none-eabihf` (Cortex-M4F) | `all-features` | `--all-features` | 136,404 | 0 | 18,440 | 154,844 |

### 3. 主站 MAC 索引与收帧性能

`MacId` 取值为 0 到 63。每个索引项占 1 字节，零表示空槽，非零值为槽号加一。协议状态按实际配置的容量分配，`N` 仍限制远端节点数，`C` 仍限制 I/O 通道总数。

- 节点和通道的定点查询均为 O(1)。I/O 按 MAC 查找一行，行内 4 个槽号分别对应组播 Poll、COS/Cyclic、Bit-Strobe 和 Poll。双向事件的确认帧复用 Poll 响应 ID。单向事件与普通 Poll 可以同时存在。
- `Scanner` 使用两个 64 字节索引和 `4 × C` 字节的通道路由，独立的 `HostPing` 使用一个 64 字节索引。引入索引时 x64 的 `Scanner<4, 8, 128, 32, 2, 16>` 由 8512 增至 8672 字节，C 接口预留的 10240 字节不变。
- 收到普通周期输入时，只有空数据与非空数据切换才需要重新计算 I/O 状态。定时器到期、调度发送和处理共享命令时仍可能遍历多个槽位。

用 `cargo run --release --locked -p devicenet-host --example scanner_rx` 执行[主站基准](crates/devicenet-host/examples/scanner_rx.rs)。下表保留 MAC 索引改动时的历史数据。使用同一测量程序，在本机 x64 上交替运行基线（`beedfec`）与索引版本（`10807ee`）5 轮。每轮固定逻辑时钟，取 7 批各 32,768 次操作的中位数，再取 5 轮中位数。表中为每次操作的 CPU 耗时（ns），不含总线、驱动、建连和计时器调度。

| 节点数 | Cyclic 收帧，基线 → 索引 | 非目标收帧，基线 → 索引 | 查询状态和输入，基线 → 索引 |
| ---: | ---: | ---: | ---: |
| 1 | 8 → 6 | 5 → 4 | 1 → 2 |
| 8 | 29 → 8 | 27 → 4 | 3 → 3 |
| 32 | 105 → 7 | 112 → 4 | 10 → 3 |

Cortex-M0 独立 Poll 探针采用 `IO_CAP = 255`。Class 2 处理 9 字节命令并回复 4 字节时，模拟栈写入水位从 596 降至 284 字节。命令和回复同为 255 字节时从 596 降至 572 字节。探针包含测试应用和驱动，独立探针的代码段增加 384 字节。

[资源预算](scripts/resource-budget.json)分别约束 Flash（`text + data`）、静态 RAM（`data + bss`）与 M0 栈写入水位。默认限额按测试构建设置，可通过 `-Budget` 指定项目预算。19 个 M0 仿真程序的最高水位为 2380 字节，默认限额为 3072 字节。测量仅覆盖实际写过的栈地址与执行到的路径，中断嵌套、未写入的栈帧和生产回调需在目标板另行评估。

---

## 构建与验收命令

在 Windows PowerShell 7 中运行 [verify.ps1](scripts/verify.ps1) 完整验证。Rust 阶段使用当前工具链与 1.88.0，需安装 Clippy、rustfmt 以及两个 Thumb 目标。Embedded 阶段需要 cbindgen、Clang/LLD、LLVM 工具、MSVC SDK 及可导入 Unicorn 的 Python。该阶段输出 `target/ffi-check/resource-usage.json`。验证过程中无需 CAN 适配器。

```powershell
pwsh -NoProfile -File scripts/verify.ps1
# 分阶段运行
pwsh -NoProfile -File scripts/verify.ps1 -Stage Rust
pwsh -NoProfile -File scripts/verify.ps1 -Stage Embedded -Budget scripts/resource-budget.json
```

单项复测及可选的本机台架检查可使用以下命令。

```powershell
# 1. 代码格式、Clippy（全特性 & 零特性）与零告警 Rustdoc
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy --workspace --all-targets --no-default-features --locked -- -D warnings
$env:RUSTDOCFLAGS = "-D warnings -D missing-docs -D rustdoc::all"
cargo doc --workspace --no-deps --no-default-features --locked
cargo doc --workspace --no-deps --all-features --locked

# 2. Rust 全量单元测试、集成测试与文档测试
cargo test --workspace --all-features --locked
cargo test --workspace --locked
cargo test --workspace --no-default-features --locked
cargo test --workspace --doc --all-features --locked
cargo +1.88.0 test --workspace --all-features --locked

# 3. 裸机 no_std 与裁剪交叉编译检查（Cortex-M4F）
cargo check --workspace --no-default-features --target thumbv7em-none-eabihf --locked
cargo check --workspace --all-features --target thumbv7em-none-eabihf --locked
cargo check -p devicenet-ffi --no-default-features --features "host" --target thumbv7em-none-eabihf --locked

# 4. cbindgen 头文件漂移校验 + C99/C11/C++17 探针 + Windows C11 + Cortex-M0/M4F 零堆与裁剪矩阵
pwsh -File scripts/gen-headers.ps1 -Check
pwsh -File scripts/test-ffi.ps1 -CortexM0
# 可选，安装 Unicorn 后用 8 KiB 栈模拟执行 Cortex-M0 测试程序
python scripts/test-cortex-m0.py

# 5. CT31.5-DN 二进制地标、结构化用例与代码行号校验
python scripts/verify_ct31_5_catalog.py

# 6. 仅使用同一虚拟总线上的两个 Kvaser 虚拟通道
cargo rustc --release -p devicenet-ffi --locked --crate-type cdylib -- --cfg devicenet_staticlib
python scripts/test-kvaser-virtual.py
```

- 虚拟 CAN 驱动级互操作回归见 [test-kvaser-virtual.py](scripts/test-kvaser-virtual.py)（在双虚拟通道间收发真实经典 CAN 帧）。
- 打包独立 C SDK 归档（含头文件、示例、x64/M0/M4F 静态库与本 `README.md`）：`pwsh -File scripts/test-ffi.ps1 -PackageSdk`。
- 物理 CAN 总线电气时序、真实硬件断电保持与完整 ODVA CT31.5-DN 实机 5-run 一致性日志需要在实机台架验收。下文所列日志来自历史固件，当前源码的验证范围为软件回归、交叉编译和仿真。

---

## ODVA 规范与 CT31.5-DN 证据索引

协议基线以 **CIP Vol. 1 Ed. 3.37** 与 **DeviceNet Vol. 3 Ed. 1.16** 为准，同时追踪 **CT31.5-DN（CIP Vol. 1 Ed. 3.40）** 实测版差（例如 `> 0x7F` 显式服务静默丢弃 `0x7FF` 豁免移除与 `< 8B` 非分片显式首片 `Too_Much_Data`）。修改协议行为时须在测试或变更说明中标明规范版次与条款号。

### 1. 本机协议规范与 CT31.5-DN 工具基线

| 资料路径 | 版本 / 摘要与用途 |
| --- | --- |
| `D:\协议文件\devicenet\Vol1_3.37.pdf` | CIP Vol. 1 Ed. 3.37：§2-4 消息路由、§3-4 Connection、Ch. 4 对象模型、§5A-2/3/5 Identity/MR/Assembly、§5A-35..§5A-39 S 系列对象、§6-29 MFC（`0x1A`）、§6-39 EMFC（`0x27`）、附录 A/B/C 服务/状态/编码。 |
| `D:\协议文件\devicenet\Vol3_1.16.pdf` | DeviceNet Vol. 3 Ed. 1.16：§2-2..§2-4 CAN ID/入网/重复 MAC/连接建立、§2-7..§2-9 显式/I/O/分片、§3-5..§3-16 预定义连接集/I/O/Group 2 Only、§5-4 DeviceNet 对象、§6-2 必选对象、Ch. 7 EDS。 |
| `C:\ODVA\CT31.5_DeviceNetConform\DNetCT.exe` | CT31.5-DN 主程序（PE32 x86，`ImageBase = 0x00400000`，SHA-256 `292B98AB72CA007395309CE4D00B8CA9F337C9B9FFE4188F53943614E734C8E8`），完整 18 类 vtable、53 处二进制地标与 30 个结构化用例见 [ct31_5_emfc_catalog.json](docs/ct31_5_emfc_catalog.json)。 |
| `C:\ODVA\CT31.5_DeviceNetConform\DeviceNet Protocol Test Procedure.pdf` | 节点地址/波特率 5-run 测试矩阵与拨码/网络断电流程（PUB00019 v2.7）。 |
| `C:\ODVA\CT31.5_DeviceNetConform\DeviceNet_PCTS.pdf` | DeviceNet 适配层一致性测试规范（PUB00167，Rev. CT-31.5）。 |
| `C:\ODVA\CT31.5_DeviceNetConform\CIP_PCTS.pdf` | CIP 公共对象与 S 系列对象一致性测试规范（PUB00166R28，§4.33–§4.37）。 |
| `C:\ODVA\CT31.5_DeviceNetConform\CIP Conformance Test Software User Manual.pdf` | CT 操作手册、STC 对话框与 CLI `.cfg` 语法（PUB00182R8）。 |

### 2. 既有 CT 日志、厂商参考与定向反编译证据

- **定向反编译记录（显式分片 ACK，Vol. 3 §2-9.3）：** 使用 **pefile** 与 **Capstone**（首选基址 `0x400000`）核对上述 CT31.5-DN SHA-256 的 `DNetCT.exe`：
  - 构帧函数 `RVA 0x101AF0`（`VA 0x501AF0`，`ret 8` 双栈参）向帧上下文 `+0x422` 写入长度 `3`、`+0x41B` 写入 `0xC0 | count`、`+0x41C` 写入 ACK 状态。
  - 测试函数 `RVA 0x101470`（`VA 0x501470`，引用字符串资源 `0xFB`/`0xFC`）在 `RVA 0x1015D1` 发送错误首片 ACK（计数 `3`、状态 `0`），待检查函数 `RVA 0x0FFD90` 返回低字节 `0` 后在 `RVA 0x1015FD` 发送正确 ACK（计数 `0`、状态 `0`）。
  - 对照 `GT-2000-D.log` 记录号 55–63（控制器 MAC 1、设备 MAC 2）：收到 `0x414 [81 C3 00]` 后设备重发首片，收到 `0x414 [81 C0 00]` 后设备续发 `0x413 [81 41 06 07 08 09 0A 11]`。
- **CT31.5-DN 新增二进制版差（相对 CT31.4-DN）：** ① `RVA 0x09A067`（`VA 0x007AF390`）移除 CIP 2026 年 4 月豁免，强制 `> 0x7F` 服务码静默丢弃（无应答 `0x7FF`）；② `CXprtLyrTest` `RVA 0x0FFAB0` / `0x100A43` 实现 `DeviceNet_PCTS` §2.0.2 Step 15，`Consumed_connection_size < 8` 非分片设备收到显式首片须立即回复 `ACK_TOO_MUCH_DATA (0x01)`；③ `CDNObjTest` `RVA 0x04E7FA` 将从机产生 I/O 长度校验放宽为 `<= Produced_connection_size`（`jbe`）；④ `CDNObjTest` `RVA 0x04BDFD` / `0x04C236` 与 `CG2SrvrTest` `RVA 0x062626` 新增 `0x4B` 空响应保护及 UCMM 预定义显式分配要求；⑤ `CIdObjTest` `RVA 0x063917` 在 Type 1 Reset 3.3 s 停收 EM 轮询期内提前记录 DupMAC 以避免重复等待。
- **本机既有 CT 日志：** `h06_emfc.log`（`DP-6000-D`，CT31.5-DN Conformance Mode 全量 0 错误）、`GT-1000-D.{stc,log}`（MFC `0x1A`，DeviceNet 对象单项 0 错误）、`GT-2000-D-0X27.{stc,log}`（EMFC `0x27`，S-Analog Actuator 单项 0 错误）、`GT-2000-D.{stc,log}`（按 MFC 运行的历史故障对照日志）。
- **厂商产品参考（非规范强制）：** `D:\协议文件\devicenet\905006A_MC-DG8xx_Series_DeviceNet_MFC_User_Manual.pdf`、`164J204-RA-GP200_EDS_v1_2 (2).eds`（EMFC 39 参考 EDS）、`P01_DEVICENET_DICTIONARY.xlsx`。

### 3. 条款与软件回归验证入口

| 实现范围 | 规范条款 / CT 依据 | 项目内验证入口 |
| --- | --- | --- |
| 重复 MAC、BOI 持久化与硬件拨码 | Vol. 3 §2-3、§5-4.2.3；DeviceNet PCTS BOI/拨码用例 | [persistence.rs](crates/devicenet-device/tests/persistence.rs) · [persistence.c](crates/devicenet-ffi/tests/c/persistence.c) · [switches_and_cal.c](crates/devicenet-ffi/tests/c/switches_and_cal.c) |
| Group 2 Only 分配、显式访问、Poll 与释放 | Vol. 3 §3-5、§3-11、§3-14、§3-15 | [group2.rs](crates/devicenet-host/tests/group2.rs) · [group2_session.c](crates/devicenet-ffi/examples/group2_session.c) |
| UCMM 打开/关闭、4 种短格式与高位地址 | Vol. 3 §2-7.2、表 2-7.4、§2-7.3、§2-9.3、§3-3 | [ucmm_connection.rs](crates/devicenet-device/tests/ucmm_connection.rs) · [ucmm_formats.rs](crates/devicenet-device/tests/ucmm_formats.rs) · [ucmm.rs](crates/devicenet-host/tests/ucmm.rs) |
| 显式与 I/O 分片、快照防撕裂与重复末片 ACK | Vol. 3 §2-9.2、§2-9.3；`DNetCT.exe` `0x101470`/`0x101AF0` | [fragmented_poll.rs](crates/devicenet-device/tests/fragmented_poll.rs) · [explicit_transport.rs](crates/devicenet-emfc/tests/explicit_transport.rs) · [explicit_fragments.c](crates/devicenet-ffi/tests/c/explicit_fragments.c) |
| 5 种预定义 I/O 模式（Poll/Strobe/Multicast/COS/Cyclic） | Vol. 3 §3-5、§3-8、§3-10..§3-13；Vol. 1 §5A-31 | [predefined_commands.rs](crates/devicenet-device/tests/predefined_commands.rs) · [cos_cyclic.rs](crates/devicenet-device/tests/cos_cyclic.rs) · [io.rs](crates/devicenet-host/tests/io.rs) · [predefined_io.c](crates/devicenet-ffi/tests/c/predefined_io.c) |
| 主站地址边界、252 路 I/O、槽位复用和 ACK 分流 | Vol. 3 §§2-2、3-7、3-13 | [mac_index.rs](crates/devicenet-host/tests/mac_index.rs) |
| 主站入网、混合调度、故障恢复与 Group 2 代理 | Vol. 3 §2-3、§3-15.2/.3 | [scanner_network.rs](crates/devicenet-host/tests/scanner_network.rs) · [proxy.rs](crates/devicenet-host/tests/proxy.rs) · [scanner_mixed.rs](crates/devicenet-host/tests/scanner_mixed.rs) · [scanner_mesh.c](crates/devicenet-ffi/tests/c/scanner_mesh.c) |
| MFC/EMFC Assembly、INT/REAL 互斥与 S 系列对象 | Vol. 1 §5A-35..§5A-39、§6-29、§6-39；CIP PCTS §4.33–§4.37 | [cip-semiconductor-objects](crates/cip-semiconductor-objects/src/lib.rs) · [real_profile.rs](crates/devicenet-emfc/tests/real_profile.rs) · [profile_int.c](crates/devicenet-ffi/tests/c/profile_int.c) · [profile_real.c](crates/devicenet-ffi/tests/c/profile_real.c) |
| 超时重试、16/16 配置分片、EPR 回包 | Vol. 3 §§2-7.3、2-9.3、2-10.2 | [explicit.rs](crates/devicenet-host/src/explicit.rs) · [scanner_groups.rs](crates/devicenet-host/tests/scanner_groups.rs) |
| Packed / Padded EPATH、Assembly 长度 | Vol. 1 §§C-1.4.2、C-1.5、表 5A-5.4 | [cip.rs](crates/devicenet-core/src/cip.rs) · [assembly.rs](crates/devicenet-core/src/classes/assembly.rs) |
| MFC/EMFC 设备描述与网络能力 | Vol. 1 §§6-29、6-39、7-3，Vol. 3 §7-6 | [generation.rs](crates/devicenet-eds/tests/generation.rs) · [profile_parameters.rs](crates/devicenet-eds/tests/profile_parameters.rs) |
| Identity 7 项必选属性、复位、`MSP` 与自定义扩展 | Vol. 1 §5A-2.3/.4、§A-4.10、Table 4-4.1；Vol. 3 §5-3 | [multiple_service_packet.rs](crates/devicenet-device/tests/multiple_service_packet.rs) · [product_identity.c](crates/devicenet-ffi/tests/c/product_identity.c) · [custom_objects.c](crates/devicenet-ffi/tests/c/custom_objects.c) · [ct31_5_emfc_catalog.json](docs/ct31_5_emfc_catalog.json) |
