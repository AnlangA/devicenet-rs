# DeviceNet C11 SDK

本 SDK 提供零堆分配（`#![no_std]`、编译期静态容量）的 DeviceNet C99/C11/C++17 接口，由 **7 个全部由 `cbindgen` 自动生成的头文件**（零手写偏移/漂移）和对应目标静态库组成。所有结构体字段与 `extern "C"` 函数签名均使用定宽整数 `typedef`（无裸 C `enum` 参数或字段），在 x86_64、Cortex-M0、Cortex-M4F 及 ARM Compiler 6 `-fshort-enums` 下 ABI 完全一致。

## 头文件清单（均由 `scripts/gen-headers.ps1` 生成）

- **`include/devicenet.h`**：核心协议类型（`dn_can_frame_t`、`dn_request_t`、`dn_status_t`、`dn_cip_status_t`、`dn_tx_token_t`、`dn_net_state_t`、`dn_indicator_status_t`、`dn_device_diagnostics_t`、`dn_baud_rate_t`、`dn_reset_type_t`、`dn_switch_config_t`、`dn_device_config_t`、`dn_device_hooks_t`、`dn_nv_key_t`、`dn_vendor_assembly_spec_t`、`dn_assembly_hooks_t`、`dn_custom_object_hooks_t`）、编译期协议栈版本查询（`dn_stack_version()` / `dn_stack_version_len()`，支持 `DEVICENET_STACK_VERSION` 覆盖）、统一从机生命周期、扩展对象、诊断计数与同步驱动接口（`DN_DEVICE_STORAGE_BYTES = 4096`，`DN_DEVICE_STORAGE_WORDS = 512`，8 字节对齐；`dn_device_init`、`dn_device_deinit`、`dn_device_set_hooks`、`dn_device_set_product_name`、`dn_device_set_custom_objects`、`dn_device_set_assemblies`、`dn_device_diagnostics`、`dn_device_reset_diagnostics`、`dn_device_boi`、`dn_device_indicator_status`、`dn_device_update_hardware_switches`、`dn_device_mac_id`、`dn_device_baud_rate`、`dn_device_pending_baud_rate`、`dn_device_pending_tx` / `dn_device_tx_complete`）。自动包含 `devicenet_cip.h`；定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC` 时自动包含 `devicenet_profiles.h`；定义 `DN_ENABLE_HOST` 时自动包含 `devicenet_host.h`。
- **`include/devicenet_profiles.h`**：统一的 MFC（`0x1A`）与 EMFC（`0x27`）钩子表（`dn_mfc_hooks_t`、`dn_emfc_hooks_t`、`dn_profile_caps_t`）、紧凑 68 字节标签联合 `dn_standard_value_t`（`val.data.*`）、任意槽位数量 S-Gas Calibration 遍历回调（`visit_gas_calibrations` / `dn_gas_calibration_entry_t`）、S-Analog Sensor 校准参数（`dn_sensor_calibration_t`，使用 CIP 服务码 `service = 0x4B/0x4C`）及复用于 `devicenet.h` 的厂商自定义 Assembly（`0x04`，MFC/EMFC 限实例 `100..=199`，最多 `DN_MAX_VENDOR_ASSEMBLIES = 8`）描述符（`dn_vendor_assembly_spec_t`，`DN_IO_DIR_INPUT`/`DN_IO_DIR_OUTPUT`）。通过 `dn_mfc_init(storage, bytes, config, device_hooks, profile_hooks)` / `dn_emfc_init(...)` 一次性初始化；两类 profile 完全隔离，可同时开启 `-DDN_ENABLE_MFC -DDN_ENABLE_EMFC`。自动包含 `devicenet_semiconductor.h` 及 `devicenet_mfc.h` / `devicenet_emfc.h`。
- **`include/devicenet_host.h`**：Node Ping（`dn_host_*`，`DN_HOST_CAPACITY = 8`，`DN_HOST_STORAGE_BYTES = 512`）、独立 Group 2 Only 客户端（`dn_group2_*`，`DN_GROUP2_STORAGE_BYTES = 1024`，`DN_SESSION_EXPLICIT_CAP = 64`，`DN_SESSION_IO_CAP = 255`）、独立 UCMM 动态显式客户端（`dn_ucmm_*`，`DN_UCMM_STORAGE_BYTES = 512`），共享统一结果结构 `dn_session_result_t`（含 `body_format` 字段），以及多节点调度 Scanner + Group 2 Proxy（`dn_scanner_*`，`DN_SCANNER_PEERS = 4`，`DN_SCANNER_CHANNELS = 8`，`DN_SCANNER_EXPLICIT_BYTES = 128`，`DN_SCANNER_IO_BYTES = 32`，`DN_SCANNER_ACK_BYTES = 16`，`DN_SCANNER_TOOLS = 2`，`DN_SCANNER_STORAGE_BYTES = 10240`，含 `dn_scanner_write_bit_strobe`、`dn_scanner_set_bit_strobe_idle`、`dn_scanner_take_reset`）。所有 5 类句柄统一采用 token 化发送完成协议（`dn_*_pending_tx(s, frame, token)` + `dn_*_tx_complete(s, token, sent)`）。
- **标准协议枚举头文件（源自 `crates/devicenet-ffi/src/protocol_enums/*.rs`，支持独立 `#include`）**：
  - `include/devicenet_cip.h`：CIP Vol. 1 & DeviceNet Vol. 3 类 ID（`DN_CIP_CLASS_*`）、实例、服务、通用/附加状态码（`DN_CIP_STATUS_*`、`DN_DN_EXT_STATUS_*`）、数据类型（`DN_CIP_TYPE_*`）、分配选择位（`DN_DN_ALLOC_*`）、Identity Reset 类型（`DN_CIP_RESET_*`）、BOI（`DN_DN_BOI_*`）与对象 `0x01..=0x05`、`0x2B` 属性。
  - `include/devicenet_semiconductor.h`：CIP Vol. 1 §5A-35..§5A-39 S 系列对象（`0x30..=0x34`）类 ID、服务（`DN_SEMI_SUP_SVC_*`、`DN_SEMI_SENSOR_SVC_*`）、属性、状态/异常位掩码（`DN_SEMI_DEV_STATUS_*`）、执行器 Override（`DN_SEMI_ACTUATOR_OVERRIDE_*`）与工程单位分组。
  - `include/devicenet_mfc.h`：MFC（`0x1A`，CIP Vol. 1 §6-29）设备类型、实例计数、Assembly ID/长度与设备异常位（含 `DN_MFC_DEV_EXC_READING_NOT_VALID`）。
  - `include/devicenet_emfc.h`：EMFC（`0x27`，CIP Vol. 1 §6-39）设备类型、3 路传感器实例、Assembly ID/长度、设备异常位掩码与保留位掩码（`DN_EMFC_EXC_*_RESERVED_*`）。
  - 重新生成与漂移校验：`pwsh -File scripts/gen-headers.ps1` / `pwsh -File scripts/gen-headers.ps1 -Check`（使用 `cbindgen` CLI，不增加任何 Cargo 依赖）。

## 生命周期与内存契约

1. **静态零初始化、固定地址与防重入**：所有 5 类 `*_storage_t` 对象均以 `uint64_t words[DN_*_STORAGE_WORDS]` 实现 8 字节自然对齐，由 `slot::FfiSlot` 状态机管理。首次使用前须用 `DN_STORAGE_INIT` 清零并保持固定地址；外部须串行化调用（含 ISR）；在任意同步回调内对同一实例重入调用安全返回 `DN_BUSY`，跨句柄类型误传返回 `DN_STATE`。
2. **钩子按值拷贝**：`dn_device_init`、`dn_device_set_hooks`、`dn_device_set_custom_objects`、`dn_device_set_assemblies`、`dn_mfc_init`、`dn_emfc_init` 均将钩子函数指针、`ctx` 以及自定义类 ID / Assembly 描述符表按值拷贝至实例槽位；调用者只需保证 `ctx` 及非空回调函数在替换或 `deinit` 完成前有效，且回调函数不得 unwind 或 `longjmp`。
3. **初始化前置条件**：
   - `dn_device_hooks_t`：可在 `dn_{device,mfc,emfc}_init` 时直接传入，或通过 `dn_device_set_hooks` 在 `Online` 之前安装/更新。NV 回调（`nv_load` + `nv_save`）须成对提供且仅可绑定一次（须在 `Online` / `Fault` 及任何 `0x03/1/3` 访问前）；修改产品名应使用 `dn_device_set_product_name`（1..=32 UTF-8 字节，绝不覆盖已安装的钩子）。
   - **自定义 CIP 对象扩展（`dn_device_set_custom_objects`）**：适用于通用从机（`dn_device_init`）、MFC（`dn_mfc_init`）与 EMFC（`dn_emfc_init`），须在 `Online` / `Fault` 前注册；最多声明 `DN_MAX_CUSTOM_CLASSES = 8` 个互异类 ID（禁止 `0x0000`、内建类 `0x01..=0x05` / `0x2B`；MFC/EMFC 额外禁止与 S 系列 `0x30..=0x34` 冲突）。注册类自动出现在 Message Router `0x02/1/1`（`Object_list`）中，显式请求（含 `Multiple_Service_Packet` `0x0A` 子请求）统一回调 `dn_custom_dispatch_fn`，支持返回任意非零 CIP 通用状态及可选附加状态（`out_additional` / `out_has_additional`）。
   - **通用 C 从机 I/O Assembly（`dn_device_set_assemblies`）**：仅适用于 `dn_device_init` 创建的通用从机（MFC/EMFC 调用返回 `DN_STATE`），须在 `Online` 前且在任何 `dn_device_select_predefined` / `dn_device_select_ack` 绑定前调用；最多支持 `DN_MAX_VENDOR_ASSEMBLIES = 8` 个非零实例（`1..=65535`，长度 `1..=DN_IO_CAPACITY`），自动在 `0x02/1/1` 中宣告 `0x04` 并启用显式 `0x04` 访问、动态路径配置及 Poll / Bit-Strobe / Multicast Poll / COS / Cyclic I/O。
   - `dn_device_select_predefined`、`dn_device_select_ack`、`dn_device_set_ucmm_body_formats`：仅在对应连接未打开/占用时允许变更；其中 `dn_device_select_predefined` 与 `dn_device_predefined_capability` 统一使用 `DN_DN_ALLOC_*` 位掩码常量。
4. **COS 采样周期**：`dn_device_config_t.cos_sample_period_ms` 与 `dn_device_set_cos_sample_period_ms` 语义完全统一：`0` 表示仅通知触发（配合 `dn_device_notify_cos_dirty`），`> 0` 表示周期采样毫秒数。
5. **身份复位、BOI 与诊断计数**：`dn_device_reset(device, reset_type)` 与总线 `Reset (0x05)` 将 `DN_CIP_RESET_POWER_CYCLE (0)` / `DN_CIP_RESET_RESTORE_OUT_OF_BOX (1)` 透传至 `dn_device_hooks_t.on_reset`；Type 1 同时触发 `nv_clear_all`。`dn_device_boi(device, &boi)` 可直接读取当前生效的 BOI 行为而不触发 NV 锁定或构造显式分发请求。`dn_device_diagnostics(device, &diag)` 读取轻量级饱和 `uint32_t` 诊断快照（`dn_device_diagnostics_t`，40 字节，含收发帧、忙丢帧、静默丢弃、分片错误/重试与总线关闭计数，跨 `Reset` 持久保留），由 `dn_device_reset_diagnostics(device)` 独立清零；Message Router `0x02/1` 同时支持 `DN_CIP_SVC_MULTIPLE_SERVICE_PACKET (0x0A)`（子服务失败返回 `DN_CIP_STATUS_EMBEDDED_SERVICE_ERROR = 0x1E`）。

## 错误码（`dn_status_t`，无冲突编码）

- **通用状态（`0..-6`）**：`DN_OK (0)`、`DN_EMPTY (-1)`、`DN_INVALID (-2)`、`DN_STATE (-3)`、`DN_BUSY (-4)`、`DN_TOO_SMALL (-5)`、`DN_CONFLICT (-6)`。
- **Node Ping / Scanner 表项（`-16..-18`）**：`DN_HOST_DUPLICATE (-16)`、`DN_HOST_FULL (-17)`、`DN_HOST_UNKNOWN (-18)`。
- **客户端 / 会话 / Scanner 协议错误（`-32..-45`）**：`DN_COMPETING_CONTROLLER (-32)`、`DN_GROUP2_UCMM_CAPABLE (-33)`、`DN_GROUP2_OPEN_REJECTED (-34)`、`DN_GROUP2_UNEXPECTED_RESPONSE (-35)`、`DN_GROUP2_CLOSE_UNCONFIRMED (-36)`、`DN_POLL_NOT_CONFIGURED (-37)`、`DN_UNSUPPORTED_FORMAT (-38)`、`DN_FRAGMENTED_RESPONSE (-39)`、`DN_MALFORMED_RESPONSE (-40)`、`DN_TIMEOUT (-41)`、`DN_LINK_LOST (-42)`、`DN_REMOTE_ERROR (-43)`、`DN_TOO_LARGE (-44)`、`DN_FRAGMENT_REJECTED (-45)`。
- **CIP 通用状态码（`dn_cip_status_t`，`0x00..=0xFF`）**：所有 profile 应用回调直接返回标准 CIP 通用状态码（`DN_CIP_STATUS_SUCCESS = 0x00`，其余 `0x01..=0xFF` 透传为正值 `dn_status_t` 或 CIP Error Response）。

## 构建与链接命令

### Windows x64（MSVC + LLVM `clang`）

```powershell
cargo rustc --locked -p devicenet-ffi --release --all-features --crate-type staticlib -- --cfg devicenet_staticlib
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC -DDN_ENABLE_HOST -fuse-ld=lld <app.c> target/release/devicenet_ffi.lib -o app.exe
```

### Cortex-M4F（`thumbv7em-none-eabihf` 裸机无堆链接）

```powershell
# 全特性静态库（MFC + EMFC + UCMM + 全 I/O + Host）
cargo rustc --locked -p devicenet-ffi --release --all-features --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib

# 按需裁剪示例：仅 Group 2 Only + Poll + EMFC（如 DP-6000 / BD_H06 固件）
cargo rustc --locked -p devicenet-ffi --release --no-default-features --features "group2-only,poll,emfc" --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib

# 按需裁剪示例：独立 Host / Scanner（配合 -DDN_HOST_ONLY）
cargo rustc --locked -p devicenet-ffi --release --no-default-features --features host --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib

clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC -DDN_ENABLE_HOST --target=thumbv7em-none-eabihf -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard -fshort-enums -ffreestanding -fno-builtin -Os -c <app.c> -o app.o
ld.lld --gc-sections --no-undefined --entry=main app.o target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a -o app.elf
```

### 自动化回归（头文件校验 + Windows C11 + Cortex-M0/M4F 零堆检查）

```powershell
pwsh -File scripts/gen-headers.ps1 -Check
pwsh -File scripts/test-ffi.ps1 -CortexM0
```
