# C 接口与线上协议的一致性

本页按 CIP Vol. 1 Ed. 3.37 和 DeviceNet Vol. 3 Ed. 1.16 核对 C 应用通过 `devicenet-ffi` 观察到的行为。“已测”指本地 Rust 或 C 测试通过。“已修复”指本轮补齐实现并通过相关测试。“静态核对”指核对了代码和标准，尚未用独立报文覆盖。本页列出的负返回值、存储大小、缓冲区所有权和特性开关均为本库的接口约定。

## 从站接入与对象服务

实现入口为 [device.rs](../../crates/devicenet-ffi/src/device.rs)、[dictionary.rs](../../crates/devicenet-ffi/src/device/dictionary.rs)、[custom.rs](../../crates/devicenet-ffi/src/device/custom.rs) 和 [profiles.rs](../../crates/devicenet-ffi/src/device/profiles.rs)。对应的 Rust 用例位于 [device/tests.rs](../../crates/devicenet-ffi/src/device/tests.rs) 和 [capabilities.rs](../../crates/devicenet-ffi/tests/capabilities.rs)。

| 条款或对象 | 要求与 C 调用边界 | 证据 | 结论 |
| --- | --- | --- | --- |
| Vol. 1 §§5A-2.3.1.1–6，Identity 实例 1 | 普通设备的产品代码、序列号和次版本均非零，主版本为 1–127。初始化前拒绝保留的厂商号和仅供嵌入组件使用的类型 0xC8，失败不占用槽位。实际厂商号授权和序列号唯一性由生产方核实。 | `parse_device_config`、`invalid_instance_one_identity_never_occupies_the_device_slot` | 已修复 |
| Vol. 1 §§5A-2.3.1.7、C-2.1.2，产品名 | C 传入 UTF-8 和字节数，最多 32 个 Latin-1 字符。32 个双字节字符占 64 个输入字节，线上为长度 32 和 32 个单字节字符。拒绝超长、截断或无法表示的输入，保留原名称。 | `product_name_accepts_32_latin1_characters_and_preserves_prior_value_on_error` | 已修复 |
| Vol. 3 表 5-4.3、§§5-4.2.1–2，拨码 | 读取值上限为 99、9。显式硬件模式的有效挡位优先，PGM 挡位使用软件设置。C 的 `DN_SWITCH_DEFAULT` 固定对应轴，另一轴使用硬件或软件时也不会写入固定轴的 NV 键。 | `switch_ranges_are_checked_atomically_during_configuration_and_updates`、`default_switch_axis_remains_fixed_across_nv_binding_samples_and_reset` | 已修复 |
| Vol. 3 §§5-4.2.1–4，存储、BOI 和计数 | `nv_load`、`nv_save` 必须成对。区分未保存和读写失败。设置波特率后可以先读回选定值，复位后切换活动速率。硬件不匹配通过指示状态上报。 | `failed_nv_initialization_releases_the_slot_for_a_fresh_device`、`software_switch_mode_loads_nv_and_updates_pending_baud_until_reset`、[switches_and_cal.c](../../crates/devicenet-ffi/tests/c/switches_and_cal.c) | 已测，断电保持待实机 |
| Vol. 1 §5A-2.4.1，Identity Reset | 本地调用同步报告失败。线上 Type 0、1 在确认应答发送后执行，后端失败不会生成第二次应答，产品复位通知只触发一次。 | `device_lifecycle_hooks_nv_clear_and_reset_kind`、`emfc_propagates_io_open_error_and_single_on_reset_for_wire_reset` | 已测 |
| Vol. 3 表 3-5.2，分配能力 | C 查询使用单一连接选择位，区分未编译、尚缺映射和可以分配。启用 UCMM 时可提供预定义显式连接。 | `generic_device_reports_compiled_choices_and_its_missing_poll_bindings`、`predefined_explicit_is_natively_allocatable_on_ucmm_mode` | 已测 |
| Vol. 1 §3-4.6.2、表 3-4.19，连接看门狗 | 发生超时时通知应用。新增 `dn_device_take_timeout`，按实例 1–6 分别记录最新动作。零是有效的 Timed Out，空槽返回 `DN_EMPTY`。成功读取清除单个实例，设备复位清除全部。 | `timeout_actions_are_per_instance_latched_and_cleared_by_reset`、[predefined_io.c](../../crates/devicenet-ffi/tests/c/predefined_io.c) 的 `strobed` | 已修复 |
| Vol. 1 表 5A-35.12，Supervisor | 传输连接打开或空闲命令不会启动执行。Valid I/O、关闭和超时触发相应转换。AutoReset 时即使连接仍在，超时仍使执行状态回到 Idle。后续有效数据可重新启动。 | `supervisor_io_callback_waits_for_valid_poll_data_and_respects_faults`、[profile_int.c](../../crates/devicenet-ffi/tests/c/profile_int.c) | 已修复 |
| Vol. 1 表 6-39.10，EMFC 异常明细 | 厂商明细字段的长度为 1、数据为 0。即使回调提供非零值，返回数据仍保留规定的零值。 | `sensor_calibration_12_gas_slots_and_supervisor_services_via_ffi`、`profile_int.c` 的 `test_emfc_int` | 已修复 |
| Vol. 1 §§5A-36、5A-39，校准 | 气体实例绑定实际存在的传感器，0 表示未指派。MFC 的有效传感器为 1，EMFC 可选 1–3。测试分别使用两套映射，保留未指派槽位及不匹配写入的负例。 | [profile_real.c](../../crates/devicenet-ffi/tests/c/profile_real.c) 的 `test_mfc_real_and_lock`、`sensor_calibration_12_gas_slots_and_supervisor_services_via_ffi` | 已测，修正测试数据 |
| Vol. 1 §§6-29、6-39，过程映像 | 注册时校验 INT、REAL 的读写钩子配对。读取快照校验阀位枚举和有限浮点值。实际控制器须实现所声明的全部装配，裁剪组合仅供开发测试。 | `profile_hook_pairs_reject_partial_registration_and_enable_real_together`、`profile_inputs_propagate_errors_invalid_override_and_non_finite_reals` | 已测，物理输出待实机 |
| Vol. 1 表 4-10.4–8、5A-5.2，扩展对象 | 校验厂商类、属性范围和实例是否存在。通用装配注册排除 210–239，流控设备的此接口只接受 100–199 的厂商装配。C 接口采用 16 位实例号。 | `generic_device_custom_classes_attrs_and_assemblies_validation_and_dispatch`、`ffi_vendor_attribute_ranges_are_checked_at_registration_and_dispatch`、`wildcard_connection_custom_attr_rejects_nonexistent_instances` | 已测，实例宽度受限 |
| Vol. 1 §A-4.10、附录 B，显式服务 | `dn_device_dispatch` 的正返回值为 CIP 通用错误码。错误时写入长度归零，调用方不能依赖输出内容。自定义类支持附加码，半导体回调将本库不能表示的状态映射为 0x1F。 | `DnRequest::read_from`、`cip_status_result`、`verify_wire_custom_additional_status` | 静态核对，附加状态已测 |

## 主站和传输

协议与错误转换见 [host/scanner.rs](../../crates/devicenet-ffi/src/host/scanner.rs) 和 [host/session.rs](../../crates/devicenet-ffi/src/host/session.rs)。主站的负返回码用于调用方判断错误来源，不直接写入 CAN 数据区。

| 条款或场景 | 行为 | 证据 | 结论 |
| --- | --- | --- | --- |
| Vol. 3 §2-3、Vol. 1 §5A-2，主站身份 | 启动网络前校验厂商号和序列号。配置本地完整 Identity 时另校验产品信息和名称。失败的入网请求不会启动重复地址检查。 | `scanner_identity_validates_numeric_fields_and_latin1_count`、[scanner_local.c](../../crates/devicenet-ffi/tests/c/scanner_local.c) | 已修复 |
| Vol. 3 表 2-7.5、2-7.6，UCMM | Group 2 由服务端分配标识，C 端请求使用源 ID 0。失败后的连接实例保留到确认关闭，避免占用泄漏。 | `ucmm_group2_requires_server_assigned_message_ids`、`ucmm_failed_negotiation_keeps_instance_for_close_and_checks_session_kind` | 已测 |
| Vol. 1 §3-4.5.9、Vol. 3 §3-5.2，实际 EPR | 通过 `dn_scanner_epr_ms` 读取在线实例的实际周期。请求 5 ms，设备回报 25 ms，输入看门狗为 100 ms 时可上线。看门狗为 20 ms 时拒绝上线，实例 4 查询仍给出 25 ms，同时返回 `DN_WATCHDOG_CONFLICT`（−46）。此冲突码是本库策略。 | `c_scanner_reports_negotiated_period_and_watchdog_conflict_separately`、[scanner_ack.c](../../crates/devicenet-ffi/tests/c/scanner_ack.c) | 已修复 |
| Vol. 3 §§2-7.3.4、2-9.3，错误应答 | 远端通用状态和附加码分别保留，区分附加值 0 和缺省 0xFF，负 ACK 的状态放在 `general`。独立会话取出结果后应检查 `out->status`，扫描器从函数返回值报告错误。 | `scanner_error_metadata_preserves_wire_codes` | 已测 |
| Vol. 3 §§2-9.2–3、3-13，分片与 ACK | 收发可分别使用有数据的 ACK。显式消息重组完成后，C 缓冲区太短会报告所需容量并保留结果。 | `group2_and_ucmm_fragmented_explicit_and_non_destructive_too_small`、[scanner_ack.c](../../crates/devicenet-ffi/tests/c/scanner_ack.c) | 已测 |

## ABI、容量和实际设备责任

| 接口约定 | 核查内容 | 证据 | 结论 |
| --- | --- | --- | --- |
| 定容存储 | 设备 4096 字节，Node Ping 512 字节，Group 2 会话 1024 字节，UCMM 会话 512 字节，Scanner 10240 字节。调用方按头文件零初始化并固定地址。 | [slot.rs](../../crates/devicenet-ffi/src/slot.rs) 的 `FfiSlot::assert_fits`、`static_slot_sizes_fit_declared_c_storage_bounds`、`scanner_slot_fits_10k_and_tagged_tx_and_peek_len_work` | 已测 |
| 生命周期与重入 | 初始化失败可重试。调用方串行访问，回调期间对同一存储的重入返回 `DN_BUSY`。禁止保留借用缓冲区或跨 Rust 栈非局部跳转。 | `failed_nv_initialization_releases_the_slot_for_a_fresh_device`、`reentrant_callbacks_return_busy_without_aliasing_state_or_touching_outputs` | 已测 |
| 字节和联合体 | CAN frame 只读 DLC 覆盖区间。回调结果按类型读取活跃分支，短缓冲失败时不消费会话返回值。 | `rx_accepts_only_the_bytes_written_by_the_can_driver`、`standard_value_decode_ptr_handles_uninit_tail_and_padding`、`take_result_handles_uninitialized_output_buffers_and_inactive_storage` | 已测 |
| 头文件分区 | 保持原结构体布局，新函数按主站和设备划分。核对协议枚举、状态码和符号归属。 | [header_enums.rs](../../crates/devicenet-ffi/tests/header_enums.rs) 的 `all_seven_generated_headers_are_hygienic_and_partition_every_extern_c_symbol` 等用例 | 已测 |

当前软件检查不能替代产品的真实拨码、指示灯、非易失介质寿命、驱动时钟和现场断电试验。应用需在单调毫秒时钟上调用计时入口，完成真实 CAN 发送后再确认对应令牌，并定期读取需要关注的看门狗事件。若应用要求统计每次超时，单个“最近一次”锁存不能充当事件计数器。
