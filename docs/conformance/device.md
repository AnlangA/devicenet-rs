# 从站网络属性、身份与多服务报文

以下条款省略卷号时指 DeviceNet Vol. 3 Ed. 1.16，CIP 指 Vol. 1 Ed. 3.37。属性编号为十进制。表中的“通过”或“已修复”表示软件回归结果，未测电气指标。除另注外，测试见 [网络属性复查](../../crates/devicenet-device/tests/attachment_audit.rs)、[从站单元测试](../../crates/devicenet-device/src/tests.rs)、[存储集成测试](../../crates/devicenet-device/tests/persistence.rs) 和 [Group 2 测试](../../crates/devicenet-device/tests/group2.rs)。

## DeviceNet 对象 0x03

实现见 [属性和服务](../../crates/devicenet-device/src/builtin_objects/devicenet.rs)、[拨码跟踪](../../crates/devicenet-device/src/switches.rs)、[设备生命周期](../../crates/devicenet-device/src/lifecycle.rs)。普通网络设备须为软件设置提供可用的非易失存储。`Local` 模式不在总线上收发，允许在内存内演练 MAC 和波特率。

| 条款与字段 | 规范要点和实际处理 | 测试或代码入口 | 结论 |
|---|---|---|---|
| §§5-4、6-2，实例数量 | 每个设备对象代表一个物理接入点。实例 0 为类，1 为接入点，超范围实例不落入扩展 | `every_advertised_class_protects_standard_metadata_and_accepts_extensions`、[类路由](../../crates/devicenet-device/tests/class_routing.rs) | 通过 |
| 表 5-4.1、5-4.2，类属性 1–3 | 修订号 2，最大实例号和数量各 1，均以 2 字节小端返回。类不支持单写 | `mandatory_devicenet_and_message_router_attributes_are_accessible`、`all_short_attribute_ids_match_the_base_object_matrix` | 通过 |
| §5-4.2.1，属性 1 | USINT 只允许 0–63，64–255 写入返回 0x09。硬件锁定返回 0x0E。成功响应使用旧地址，确认发送后才换址和检查重复地址 | `all_mac_baud_and_boi_bytes_validate_before_saving`、`switch_config_pgm_mode_tx_confirm_and_hw_oob_fault` | 通过 |
| §5-4.2.1，同值写入 | 仅真正改变地址才重启入网。初始值尚未存储时补写，值相同时不重复写 | `repeated_network_settings_do_not_drop_the_connection_or_rewrite_nv` | 通过 |
| §5-4.2.2，属性 2 | 编码 0、1、2 对应 125、250、500 kbit/s，其他单字节拒绝。读回配置值，复位才改变活动速率 | `all_mac_baud_and_boi_bytes_validate_before_saving`、`runtime_baud_pgm_noop_nv_sync_and_ct71_hw_to_pgm_handoff` | 通过，物理速率待硬件 |
| §§5-4.2.1–2，写入能力 | 网络模式没有存储后端时，软件地址和速率不能保证掉电保持。对合法写入报 0x0E，不切换节点。绑定后存储成功才提交 | `software_wire_writes_require_persistence`、`msp_reports_each_storage_result_and_reads_only_successful_writes` | 已修复 |
| §5-4.2.3，属性 3 | BOOL 的高 7 位须为零。0 保持故障，1 在已在线时允许重新入网。无可写后端拒绝写入 | `boi_without_storage_validates_value_before_returning_not_settable`、`boi_validates_before_saving_and_restores_across_instances` | 通过 |
| 表 2-3.1，重复 Bus-Off | 恢复期间再次 Bus-Off 进入通信故障。已故障时忽略重复中断，不无限重启 | `recovered_port_rechecks_address_and_second_bus_off_holds_in_reset`、`bus_off_in_communication_fault_and_after_dupmac_conflict_is_ignored` | 通过，驱动复位待实机 |
| §5-4.2.4，属性 4 | 本地模式模拟 300 次中断，计数饱和于 255。单写遍历全部 256 个 USINT 值均清零，仍校验 USINT 长度 | `bus_off_counter_saturates_and_any_usint_clears_it`、`base_objects_attribute_precedence_and_bus_off_counter_reset` | 通过 |
| §5-4.2.5，属性 5 | 第一个字节标记配置中和已建立的连接，第二个字节为分配方地址。复位为 00 FF。组合连接保留仍活动的伴随端 | `group2_ownership_routing_and_errors`、[分配及释放](connections.md) | 已修复 |
| 表 5-4.3，属性 6、7 | 两轴独立记录自上电或复位起是否动过。拨回原位仍保持 1。绑定存储只重算当前偏差，不清历史标记 | `attaching_storage_is_not_a_switch_reset`、`bind_storage_recomputes_switch_mismatch_flags` | 已修复 |
| 表 5-4.3，属性 8、9 | 报告当前读数，范围分别为 0–99、0–9。无效实时采样整对忽略，C 入口报告无效参数 | `switch_samples_must_fit_the_devicenet_object_ranges`、[C 接口](ffi.md) | 通过 |
| §§5-4.2.1–2、9-3，覆盖拨码 | 明确设置软件模式且读数处于有效硬件挡位时，拨码被配置禁用。保留实际读数，复位时不接管网络参数，也不误报偏差 | `overridden_dials_are_readable_without_activating_hardware_mode` | 已修复，覆盖提示灯待产品 |
| §§5-4.2.1–2，混合拨码 | 单轴固定配置与另一轴硬件拨码分离。固定轴没有需要同步的物理拨码，不覆盖已有存储 | `fixed_axis_is_not_a_second_physical_dial`、[C 拨码用例](../../crates/devicenet-ffi/tests/c/switches_and_cal.c) | 已修复 |
| 表 5-4.3，属性 10 | QuickConnect 可选，当前未提供。设备使用完整重复地址检测 | `all_short_attribute_ids_match_the_base_object_matrix` | 未启用 |
| 表 5-4.3，属性 11 | 当前普通设备不暴露安全网络编号 | 同上，单读和单写均为 0x14 | 不适用 |
| §§5-4.2.6、5-4.4，属性 12 和服务 0x4D | 可选 CAN 硬件诊断计数及清除服务未实现。软件诊断特性的收帧、丢弃等计数不能冒充这些硬件计数 | `DeviceNet::supports_attribute`、[诊断计数](../../crates/devicenet-device/src/diagnostics.rs) | 静态核对，未启用 |
| §5-4.2.7，属性 13 | 多 CIP 端口路由器的活动节点表。本项目没有声明此类路由器 | `all_short_attribute_ids_match_the_base_object_matrix` | 不适用 |
| 表 5-4.7，服务 0x05 | 从其他 CIP 端口可访问时才要求此链路复位。单口从站通过 Identity 实例 1 处理整机复位 | `DeviceNet::instance_service` | 条件不适用 |
| 表 5-4.7，服务 0x0E、0x10 | 逐一请求类与实例的短格式属性号 0–255，核对长度、响应缓冲少一字节、不可写和不支持的返回码 | `all_short_attribute_ids_match_the_base_object_matrix` | 通过，固定配置无厂商扩展 |
| 表 5-4.10，服务 0x4B、0x4C | 从请求所到的端口分配或释放。不能在本地伪造网络所有权，错误属性路径不能更改连接 | `allocation_services_validate_the_embedded_path_before_rejecting_local_access`、[连接矩阵](connections.md) | 通过 |

## Identity 与复位

身份字段与线缆格式见 [CIP 基础对象](cip.md)，下表核对 [设备入口](../../crates/devicenet-device/src/device.rs) 到网络和存储的变化。

| 条款与场景 | 实现结果 | 证据 | 结论 |
|---|---|---|---|
| CIP §5A-2.3.1，非法身份 | `Device::try_new` 返回 0x09。普通构造器和原位构造器共用入网逻辑，无效身份留在 AwaitingIdentity，不排队探测，复位也不放行 | `invalid_identity_never_starts_network_admission`、`constructors_agree_on_transport_switches_and_first_token` | 已修复 |
| CIP §5A-2.3.1.5，状态 | 有效拨码与在线参数不一致置次要可恢复故障。拨回后清当前故障，历史标志等复位再清 | `runtime_hardware_switch_change_latches_attrs_6_to_9_and_clears_minor_recoverable_on_dial_back` | 通过 |
| CIP §5A-2.7，不可恢复重大故障 | 应用报告状态位 11 时拒绝 Identity Reset，不调用复位钩子。0x10 是本项目采用的设备状态冲突码 | `major_unrecoverable_fault_cannot_be_cleared_by_identity_reset` | 已修复 |
| CIP §5A-2.4.1，Type 0 和 1 | 空参数和 0 执行上电复位，1 恢复出厂。未提供可选 Type 2。未支持的单字节类型报 0x20 | `identity_reset_type0_retains_nv_boi_while_type1_clears_nv_boi` | 通过 |
| CIP 表 5A-2.15、§5-4.2，出厂参数 | 对软件配置保存 63 和 125 kbit/s，重新构建实例和再次 Type 0 仍保持。实际硬件开关优先 | `software_factory_settings_survive_a_cold_boot_after_wire_and_local_reset` | 软件通过，真实断电待实机 |
| 同上，部分存储接口 | 批量清除回调可缺省。若清除后 BOI 仍非零，将其单独保存为 0，避免下次启动复活旧设置 | `factory_reset_clears_boi_even_without_bulk_erase` | 已修复 |
| CIP §5A-2.4.1，复位提交 | 通过网络收到复位请求时等待应答成功发送。发送重试、其他端口确认、失效令牌均不提前执行 | `pending_reply_action_is_scoped_to_originating_port_and_cleared_on_port_close`、`stale_mailbox_confirmations_do_not_advance_restarted_admission` | 通过 |
| 存储故障 | 批量清除失败时本地调用返回错误。清除完成后的键同步失败仍继续复位，未读出的键不回写。线上复位不能撤回已发送的应答 | `hardware_reset_does_not_write_an_unreadable_key`、`restore_defaults_resets_explicit_ports_even_when_switch_sync_fails` | 通过，跨键掉电原子性由后端保证 |

## Message Router 与多服务报文

实现见 [Message Router](../../crates/devicenet-device/src/builtin_objects/message_router.rs)、[MSP](../../crates/devicenet-device/src/msp.rs)、[显式传输](../../crates/devicenet-device/src/explicit.rs)。测试见 [MSP 集成用例](../../crates/devicenet-device/tests/multiple_service_packet.rs)。

| 条款与场景 | 实现结果 | 证据 | 结论 |
|---|---|---|---|
| CIP 表 5A-3.1–2，类和实例 1 | 目录按启用类升序去重。未启用的内置类不能借厂商扩展重新宣告。实现上限 64 个不同类 | `message_router_object_list_sorts_unsorted_and_duplicate_classes_without_core_sort`、`write_object_list_returns_reply_data_too_large_above_64_classes` | 通过，有容量边界 |
| CIP 表 5A-3.2，属性 2–4 | 属性 2 报告可用连接容量。未提供可选的当前使用数和连接 ID 列表 | `all_short_attribute_ids_match_the_base_object_matrix`、`CoreTransport::capacity` | 长度实测，计算逻辑静态核对 |
| CIP 表 5A-3.3，0x0A | 按特性选择是否实现。只接受实例 1，嵌套 MSP 和置应答位的子服务被拒绝 | `msp_returns_service_not_supported_when_feature_disabled`、`msp_embedded_errors_return_0x1e_and_encode_every_reply` | 通过 |
| CIP 表 A-4.17，偏移表 | 验证数量、首偏移、单调性及子报文边界，整包头非法时不分派 | `msp_validates_instances_headers_and_offsets` | 通过 |
| CIP 表 2-4.1、B-1.1，路径大小 | 缺少字数为 0x13，零字、声明长度越界或多余路由数据为 0x26，段语法错误为 0x04。后续合法子服务照常执行 | `embedded_path_size_is_distinct_from_malformed_segments_or_missing_size` | 已修复 |
| CIP §A-4.10.1，按序执行 | 先写后读可见，后端失败不伪装成功，成功的其他子服务仍保留效果 | `msp_single_and_multiple_services_execute_in_order`、`msp_reports_each_storage_result_and_reads_only_successful_writes` | 通过 |
| CIP 表 A-4.18，容量 | 每个子响应先留 4 字节。整包不足报 0x11，单项过大也保留最小错误头，附加状态按 UINT 编码 | `msp_checks_reply_buffer_capacity`、`msp_allocate_without_payload_space_reports_embedded_failure_without_leaking_owner` | 通过 |
| §2-7.3.4，部分失败 | 线上使用 DeviceNet 错误服务 0x94、状态 0x1E、附加码 FF。本地输出可读逐项结果 | `msp_over_group2_explicit_wire_fragments_and_reports_0x1e_and_0x11` | 通过 |
| §2-9.3、§3-5.4，自释放 | 释放承载自身的显式连接后保留原路由完成回复，错误地址、错误 XID、错误分片号不能推进。负确认和超时均回收 | `releasing_the_transport_in_an_msp_preserves_only_its_reply`、`a_closing_reply_cannot_leak_its_port_on_failure`、[UCMM 实测](../../crates/devicenet-device/tests/ucmm_connection.rs) | 通过 |
| CIP §§A-4.9–10，目标类型 | 带属性段的 Delete 和 Identity Reset 不得删除实例或执行复位 | `embedded_delete_cannot_target_a_connection_attribute`、`invalid_attribute_paths_cannot_trigger_instance_services` | 通过 |
| CIP §5A-2.4.1，关闭与复位组合 | 末片发送确认后才执行复位。之前收到负 ACK 或重试耗尽时清待执行动作 | `self_release_preserves_deferred_msp_actions_until_the_final_fragment`、`pending_reply_action_cleared_on_ack_rejected_and_fragment_abort` | 通过 |
