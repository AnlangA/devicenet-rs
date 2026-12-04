# DeviceNet C11 SDK

本 SDK 提供零堆分配（`#![no_std]`、编译期静态容量）的 DeviceNet C99/C11/C++ 接口，由手写 ABI 头文件、自动生成的标准协议枚举头文件和对应目标静态库组成：

- **`include/devicenet.h`**：核心协议类型（`dn_can_frame_t`、`dn_request_t`、`dn_status_t`、`dn_net_state_t`、`dn_indicator_status_t`、`dn_baud_rate_t`、`dn_reset_type_t`、`dn_switch_config_t`，其中 `dn_switch_config_t switches` 直接内嵌于 `dn_device_config_t`）、编译期协议栈版本查询接口（`dn_stack_version()` 返回静态 NUL 结尾 ASCII 字符串指针、`dn_stack_version_len()` 返回不含 NUL 的字节长度，设备端与主机端构建均无条件可用，支持通过编译环境变量 `DEVICENET_STACK_VERSION` 覆盖）、统一从机生命周期与同步驱动接口（`dn_device_storage_t` 4096 字节，内建 64 字节显式分片与 255 字节 I/O 分片；含 `dn_device_init`、`dn_device_indicator_status`、`dn_device_update_hardware_switches`、`dn_device_mac_id`、`dn_device_baud_rate`、`dn_device_pending_baud_rate`、`dn_device_pending_tx` / `dn_device_tx_complete`）、非易失存储回调（`dn_nv_callbacks_t`）及产品身份扩展（`dn_device_set_product_info`）。自动包含 `devicenet_cip.h`；定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC` 时自动包含 `devicenet_profiles.h`；定义 `DN_HOST_ONLY` 或 `DN_ENABLE_HOST` 时自动包含 `devicenet_host.h`。
- **`include/devicenet_profiles.h`**：统一的 MFC（`0x1A`）与 EMFC（`0x27`）回调表（`dn_mfc_callbacks_t`、`dn_emfc_callbacks_t`）及 S-Analog Sensor 校准钩子（`dn_device_set_sensor_calibration_callback`、`dn_sensor_calibration_t`），通过 `dn_mfc_init` / `dn_emfc_init` 初始化，单表同时支持 INT、Actuator（`0x32`）、REAL（`0xCA`）与 S 系列标准对象（`0x30..=0x34`），且两个 profile 模块完全隔离，可同时开启 `-DDN_ENABLE_MFC -DDN_ENABLE_EMFC` 并在同一事件循环中实例化多个互不干扰的设备。自动包含 `devicenet_semiconductor.h`，并在定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC` 时自动包含 `devicenet_mfc.h` / `devicenet_emfc.h`。
- **`include/devicenet_host.h`**：Node Ping（`dn_host_*`）、独立 Group 2 Only 客户端（`dn_group2_*`，内置 64B 显式分片与 255B Poll 分片）、独立 UCMM 动态显式客户端（`dn_ucmm_*`，含统一 `dn_ucmm_init`，内置 64B 显式分片）以及多节点调度 Scanner + Group 2 Proxy（`dn_scanner_*`，`DN_SCANNER_STORAGE_BYTES = 10240u`，`dn_scanner_pending_tx` / `dn_scanner_tx_complete`）。
- **标准协议枚举头文件（由 `scripts/gen-headers.ps1` 通过 `cbindgen` CLI 从对应 Rust crate 自动生成，支持独立 `#include` 与 `-std=c99 -pedantic-errors` / `-std=c11 -pedantic-errors` / `-std=c++17`）**：
  - `include/devicenet_cip.h`（源自 `devicenet-core`）：CIP Vol. 1 & DeviceNet Vol. 3 标准类 ID（`DN_CIP_CLASS_*`）、实例（`DN_CIP_INSTANCE_*`、`DN_DN_CONN_INSTANCE_*`）、服务（`DN_CIP_SVC_*`、`DN_DN_SVC_*`、`DN_DN_UCMM_SVC_*`、`DN_CIP_ACK_SVC_*`）、通用/附加状态码（`DN_CIP_STATUS_*`、`DN_DN_EXT_STATUS_*`）、数据类型（`DN_CIP_TYPE_*`）以及对象 `0x01..=0x05`、`0x2B` 的标准属性与枚举值。
  - `include/devicenet_semiconductor.h`（源自 `cip-semiconductor-objects`）：CIP Vol. 1 §5A-35..§5A-39 S 系列对象（`0x30..=0x34`）的类 ID（`DN_SEMI_CLASS_*`）、标准服务、标准属性、状态/异常位掩码、Safe State、Control Mode 与 Engineering Unit 分组。
  - `include/devicenet_mfc.h`（源自 `devicenet-mfc`）：MFC（`0x1A`，CIP Vol. 1 §6-29）设备类型（`DN_DEV_TYPE_MFC`）、传感器/执行器/控制器实例、标准 Assembly ID（`DN_MFC_ASM_*`）、Assembly 字节长度（`DN_MFC_ASM_SIZE_*`）与设备异常位（`DN_MFC_DEV_EXC_*`）。
  - `include/devicenet_emfc.h`（源自 `devicenet-emfc`）：EMFC（`0x27`，CIP Vol. 1 §6-39）设备类型（`DN_DEV_TYPE_EMFC`）、3 路传感器实例（`DN_EMFC_SENSOR_INSTANCE_{FLOW,PRESSURE,TEMPERATURE}`）、标准 Assembly ID（`DN_EMFC_ASM_*`，含 `14 = REAL Status+Flow (5B)` 与 `21 = INT Flow+Pressure+Temp (7B)`）、Assembly 字节长度（`DN_EMFC_ASM_SIZE_*`）与设备异常字节 0/1 位掩码（`DN_EMFC_DEV_EXC0_*`、`DN_EMFC_DEV_EXC1_*`）。
  - 重新生成与一致性校验：`pwsh -File scripts/gen-headers.ps1` / `pwsh -File scripts/gen-headers.ps1 -Check`（使用 `cbindgen` CLI，不引入任何 `Cargo.toml` / `Cargo.lock` 第三方依赖）。

## 生命周期与内存契约

1. **静态零初始化与固定地址**：所有 `*_storage_t` 对象须使用 `DN_STORAGE_INIT` 清零初始化并保持固定地址；所有构造函数在内部就地初始化（zero-stack-spike），避免 Cortex-M4 栈峰值。
2. **回调表按值拷贝**：`dn_mfc_init`、`dn_emfc_init`、`dn_device_bind_storage` 与 `dn_device_set_product_info` 均校验 `callbacks_bytes == sizeof(*callbacks)` 后将函数指针表与 `ctx` 按值拷贝至实例槽位；调用者只需保证 `ctx` 在 `deinit` 前有效。
3. **初始化前置条件**：
   - `dn_device_bind_storage`：仅可在 `AwaitingIdentity` / `Checking` 阶段（`Online` 及任何 `0x03/1/3` 访问前）绑定一次；违例返回 `DN_STATE`。
   - `dn_device_set_product_info`：可在通用设备及 MFC/EMFC 设备达到 `Online` / `Fault` 前设置产品名（1..=32 UTF-8 字节）与可选 `status`/`reset(ctx, reset_type)` 回调；`Online` 后返回 `DN_STATE`。
   - `dn_device_select_predefined`、`dn_device_select_ack`、`dn_device_set_ucmm_body_formats`：仅在对应连接未被打开/占用时允许变更。
4. **COS 采样周期**：`dn_device_config_t.cos_sample_period_ms` 设为 `0` 时默认采用 `1` ms 采样；运行期可通过 `dn_device_set_cos_sample_period_ms(device, 0)` 关闭周期轮询，并配合 `dn_device_notify_cos_dirty(device)` 仅在过程数据变化时触发 COS 采样与发送。
5. **身份复位类型**：`dn_device_reset(device, reset_type)` 与总线 `Reset (0x05)` 将 `DN_RESET_POWER_CYCLE (0)` / `DN_RESET_RESTORE_DEFAULTS (1)` 透传至 `reset_application(ctx, reset_type)` 与 `product_callbacks.reset(ctx, reset_type)`；Type 1 同时触发 `nv_callbacks.clear_all(ctx)`（若已提供）。

## 错误码（`dn_status_t`，无冲突编码）

- **通用状态（`0..-6`）**：`DN_OK (0)`、`DN_EMPTY (-1)`、`DN_INVALID (-2)`、`DN_STATE (-3)`、`DN_BUSY (-4)`、`DN_TOO_SMALL (-5)`、`DN_CONFLICT (-6)`。
- **Node Ping（`-16..-18`）**：`DN_HOST_DUPLICATE (-16)`、`DN_HOST_FULL (-17)`、`DN_HOST_UNKNOWN (-18)`。
- **客户端 / 会话 / Scanner（`-32..-44`）**：`DN_GROUP2_UCMM_CAPABLE (-32)`、`DN_GROUP2_OPEN_REJECTED (-33)`、`DN_GROUP2_UNEXPECTED_RESPONSE (-34)`、`DN_GROUP2_CLOSE_UNCONFIRMED (-35)`、`DN_TIMEOUT (-36)`、`DN_UNSUPPORTED_FORMAT (-37)`、`DN_FRAGMENTED_RESPONSE (-38)`、`DN_MALFORMED_RESPONSE (-39)`、`DN_REMOTE_ERROR (-40)`、`DN_POLL_NOT_CONFIGURED (-41)`、`DN_LINK_LOST (-42)`、`DN_TOO_LARGE (-43)`、`DN_COMPETING_CONTROLLER (-44)`。
- **本地对象分发正返回值（`0x01..=0xFF`）**：CIP 通用状态码。
- **应用回调返回值**：`DN_APP_OK (0)`、`DN_APP_UNAVAILABLE (1)`、`DN_APP_INVALID_VALUE (2)`、`DN_APP_CIP_STATUS(code)`。

## 构建与链接命令

### Windows x64（MSVC + LLVM `clang`）

```powershell
cargo rustc --locked -p devicenet-ffi --release --all-features --crate-type staticlib -- --cfg devicenet_staticlib
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC -DDN_ENABLE_HOST -fuse-ld=lld <app.c> target/release/devicenet_ffi.lib -o app.exe
```

### Cortex-M4F（`thumbv7em-none-eabihf` 裸机无堆链接）

```powershell
cargo rustc --locked -p devicenet-ffi --release --all-features --target thumbv7em-none-eabihf --crate-type staticlib -- --cfg devicenet_staticlib
clang -std=c11 -Wall -Wextra -Werror -Icrates/devicenet-ffi/include -DDN_ENABLE_MFC -DDN_ENABLE_EMFC -DDN_ENABLE_HOST --target=thumbv7em-none-eabihf -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard -ffreestanding -fno-builtin -Os -c <app.c> -o app.o
ld.lld --gc-sections --no-undefined --entry=main app.o target/thumbv7em-none-eabihf/release/libdevicenet_ffi.a -o app.elf
```
