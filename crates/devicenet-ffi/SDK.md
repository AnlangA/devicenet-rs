# DeviceNet C11 SDK (`DN_ABI_VERSION = 2`)

本 SDK 提供零堆分配（`#![no_std]`、编译期静态容量）的 DeviceNet C11 接口，由三份头文件和对应目标静态库组成：

- **`include/devicenet.h`**：核心协议类型（`dn_can_frame_t`、`dn_request_t`、`dn_status_t`、`dn_baud_rate_t`、`dn_reset_type_t`）、统一从机生命周期与同步驱动接口（`dn_device_storage_t` 1536 字节，内建 64 字节显式分片与 16 字节 I/O 分片）、非易失存储回调（`dn_nv_callbacks_t`）及产品身份扩展（`dn_device_set_product_info`）。定义 `DN_ENABLE_MFC` / `DN_ENABLE_EMFC` 时自动包含 `devicenet_profiles.h`；定义 `DN_HOST_ONLY` 或 `DN_ENABLE_HOST` 时自动包含 `devicenet_host.h`。
- **`include/devicenet_profiles.h`**：统一的 MFC（`0x1A`）与 EMFC（`0x27`）回调表（`dn_mfc_callbacks_t`、`dn_emfc_callbacks_t`），单表同时支持 INT、Actuator（`0x32`）、REAL（`0xCA`）与 S 系列标准对象（`0x30..=0x34`），且两个 profile 模块完全隔离，可同时开启 `-DDN_ENABLE_MFC -DDN_ENABLE_EMFC` 并在同一事件循环中实例化多个互不干扰的设备。
- **`include/devicenet_host.h`**：Node Ping（`dn_host_*`）、独立 Group 2 Only 客户端（`dn_group2_*`，内置 64B 显式分片与 16B Poll 分片）、独立 UCMM 动态显式客户端（`dn_ucmm_*`，内置 64B 显式分片）以及多节点调度 Scanner + Group 2 Proxy（`dn_scanner_*`，`DN_SCANNER_STORAGE_BYTES = 10240u`）。

## 生命周期与内存契约

1. **静态零初始化与固定地址**：所有 `*_storage_t` 对象须使用 `DN_STORAGE_INIT` 清零初始化并保持固定地址；所有构造函数在内部就地初始化（zero-stack-spike），避免 Cortex-M4 栈峰值。
2. **回调表按值拷贝**：`dn_mfc_init`、`dn_emfc_init`、`dn_device_bind_storage` 与 `dn_device_set_product_info` 均校验 `callbacks_bytes == sizeof(*callbacks)` 后将函数指针表与 `ctx` 按值拷贝至实例槽位；调用者只需保证 `ctx` 在 `deinit` 前有效。
3. **初始化前置条件**：
   - `dn_device_bind_storage`：仅可在 `AwaitingIdentity` / `Checking` 阶段（`Online` 及任何 `0x03/1/3` 访问前）绑定一次；违例返回 `DN_STATE`。
   - `dn_device_set_product_info`：可在通用设备及 MFC/EMFC 设备达到 `Online` / `Fault` 前设置产品名（1..=32 UTF-8 字节）与可选 `status`/`reset(ctx, reset_type)` 回调；`Online` 后返回 `DN_STATE`。
   - `dn_device_select_predefined`、`dn_device_select_ack`、`dn_device_set_ucmm_body_formats`：仅在对应连接未被打开/占用时允许变更。
4. **COS 采样周期**：`dn_device_config_t.cos_sample_period_ms` 设为 `0` 时默认采用 `1` ms 采样；运行期可通过 `dn_device_set_cos_sample_period_ms(device, 0)` 关闭周期轮询，并配合 `dn_device_notify_cos_dirty(device)` 仅在过程数据变化时触发 COS 采样与发送。
5. **身份复位类型**：`dn_device_reset_with` 与总线 `Reset (0x05)` 将 `DN_RESET_POWER_CYCLE (0)` / `DN_RESET_RESTORE_DEFAULTS (1)` 透传至 `reset_application(ctx, reset_type)` 与 `product_callbacks.reset(ctx, reset_type)`；Type 1 同时触发 `nv_callbacks.clear_all(ctx)`（若已提供）。

## 错误码（`dn_status_t`，无冲突编码）

- **通用状态（`0..-7`）**：`DN_OK (0)`、`DN_EMPTY (-1)`、`DN_INVALID (-2)`、`DN_STATE (-3)`、`DN_BUSY (-4)`、`DN_ABI (-5)`、`DN_TOO_SMALL (-6)`、`DN_CONFLICT (-7)`。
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
