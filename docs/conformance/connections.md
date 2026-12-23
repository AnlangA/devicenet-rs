# DeviceNet 预定义连接集与 Connection 对象核查

依据 DeviceNet Vol. 3 Ed. 1.16 §§3-2、3-5 至 3-9、3-12.3、3-13、5-4.2.5 和 CIP Vol. 1 Ed. 3.37 §3-4。DeviceNet 的专用规则优先，例如 Class 2/3 省略序列计数，预定义 I/O 在配置期设置 EPR 时隐式应用属性。Vol. 3 的部分交叉引用沿用早期表号。下文引用 Vol. 1 当前版的表 3-4.23、3-4.25、3-4.26 和 3-4.28。

**通过**表示软件用例已验证所列场景，**已修复**表示本轮重现了偏差并复测通过。**静态核对**仅检查实现，**可选未启用**表示当前实现不提供相应服务，**待实机**表示仍需硬件或认证工具验证。

## 分配、释放与父子关系

实现见 [分配和释放](../../crates/devicenet-device/src/predefined/allocation.rs)、[实例与可见状态](../../crates/devicenet-device/src/predefined/mod.rs)和 [DeviceNet 对象](../../crates/devicenet-device/src/builtin_objects/devicenet.rs)。使用[预定义连接单元测试](../../crates/devicenet-device/src/predefined/tests.rs)、[Group 2 交互测试](../../crates/devicenet-device/tests/group2.rs)和 [UCMM 交互测试](../../crates/devicenet-device/tests/ucmm_connection.rs)复核。

| 条款与场景 | 规范要求及实现核对 | 测试或静态证据 | 结论 |
|---|---|---|---|
| §3-5.1.1 表 3-5.1 | 分配参数正好 2 字节。所有者取服务参数内的 MAC ID，允许代理转发时与报头不同。地址超出 63 时拒绝 | `allocation_request`、`allocation_and_release_are_atomic` | 通过 |
| §§3-5.1.2–4 | Group 2 Only 未连接入口处理类 3 实例 1 的分配与释放。成功分配应答带报文格式，未连接口用 8/8，动态连接使用已协商格式 | `group2_ownership_routing_and_errors`、`allocation_service` | 通过 |
| §3-5.2 第 2 项、表 3-5.6 | 已有其他分配者时返回 `0C/01`，不修改所有者和掩码 | `mixed_allocations_preserve_owner_and_validate_all_choices_before_committing` | 通过 |
| §3-5.2 第 3 项 | 空掩码、缺必需的显式父连接、COS 与 Cyclic 并选、脱离事件单独抑制 ACK，均为 `09/02`。保留位或未支持的连接为 `02/02` | `all_choice_bytes_match_the_allocate_and_release_tables`、`predefined_capabilities_match_group2_allocation` | 通过 |
| §3-5.2 重复分配 | 活动连接重复申请为 `0B/02`。超时 I/O 可重新配置，重置连接配置和看门狗 | `timed_out_child_can_be_reallocated_and_returns_to_its_default_attributes` | 通过 |
| §3-5.2 第 4 项、§5-4.2.5 | 分配信息只将配置中或已建立的连接标识为活动。完整释放后掩码为零，所有者为 `FF` | `poll_allocation_establishment_timeout_and_reallocation` | 通过 |
| §§3-5.1.1、3-13、5-4.2.5.1 | COS/Cyclic 分配位代表一组连接。实例 4 已删除或超时、实例 2 仍为活动事件伴随端时，保留事件位与已选择的抑制位。独立 Poll 仍使用自己的位 | `event_allocation_is_visible_while_either_half_is_active`、`invalid_epr_rolls_back_and_companion_survives_producer_auto_delete` | 已修复 |
| §3-5.2 第 5 项 | 配置期写入 EPR 触发应用校验和建立。校验失败时保留原状态及速率，冲突指明对应属性 | `invalid_epr_rolls_back_and_companion_survives_producer_auto_delete`、`dictionary_try_io_open_and_try_reset_propagate_store_operation_failure` | 通过 |
| §3-5.2 第 6 项、§3-6 | 预定义显式连接分配后立即 Established。支持 UCMM 的设备可用动态连接申请预定义显式端口 | `ucmm_device_supports_predefined_explicit_allocation_and_use` | 通过 |
| 图 3-5.3 | 有实例 1 时由它担任父连接。否则通过动态显式分配 I/O 时，动态端口担任父连接 | `predefined_explicit_is_the_parent_even_when_allocation_arrives_over_ucmm` | 通过 |
| §3-5.2 第 7 项、图 3-5.3 | 普通父连接关闭时，若存在已建立 I/O 则保留其所有权。仅有配置中或超时子连接且父连接消失时回收 | `dynamic_parent_releases_only_children_that_have_not_established`、`reap_preserves_configuring_and_timed_out_io_siblings_with_parent_and_reaps_orphans` | 通过 |
| §§3-5.3、3-5.4 第 1–5 项 | 释放参数 1 字节，位 6 按允许的严格策略拒绝。零值、保留位和请求不存在的连接均整体拒绝。释放事件同时撤销抑制。不要求释放方与原分配者相同 | `all_choice_bytes_match_the_allocate_and_release_tables`、`group2_ownership_routing_and_errors` | 通过 |
| §3-5.4 第 6 项 | 成功 Release 后，预定义集合中没有 Established 时回收其余配置中和超时实例。外部动态显式连接不计入这个集合 | `release_without_any_established_predefined_connection_clears_the_set` | 已修复 |
| §§3-5.2、3-5.4 原子性 | 全特性固定映射下从空集合遍历 256 种分配字节，从掩码 `5F` 遍历 256 种释放字节。另测重复、混合失败和所有权冲突 | `all_choice_bytes_match_the_allocate_and_release_tables`、`allocation_and_release_are_atomic` | 通过 |
| §3-9 控制器职责 | 主站按设备分配结果配置连接。应验证返回的实际 EPR、消息体长度和主站看门狗关系 | [主站配置测试](../../crates/devicenet-host/tests/scanner_groups.rs)的 `rounded_epr_respects_the_application_watchdog_before_attaching_io` | 静态核对 |

## 连接默认值与报文标识

下表使用本机 MAC 2、控制器 MAC 1。编号以十六进制表示。属性 4 和 5 为发送和接收标识符，属性 6 为初始通信特性。默认 I/O 连接处于 Configuring，EPR、看门狗动作、PIT 均为 0。显式实例 1 处于 Established，EPR 为 2500 ms，看门狗动作为 AutoDelete。表内值由 `predefined_defaults_match_each_connection_table` 直接读取并校验，标识符来源为 Vol. 3 图 3-7.1，读写逻辑见 [Connection 实例属性](../../crates/devicenet-device/src/predefined/connection_obj.rs)。

| Vol. 3 条款 | 模式 | 实例 | 属性 3 | 属性 4 | 属性 5 | 属性 6 | 结论 |
|---|---|---:|---|---|---|---|---|
| 表 3-8.7 | 显式 | 1 | 83 | 413 | 414 | 21 | 通过 |
| 表 3-8.4 | Poll | 2 | 83 | 3C2 | 415 | 01 | 通过 |
| 表 3-8.5 | Bit-Strobe | 3 | 83 | 382 | 408 | 02 | 通过 |
| 表 3-8.6 | Multicast Poll 初始值 | 5 | 83 | 302 | FFFF | 01 | 通过 |
| 表 3-8.2 | COS，有 ACK | 4 | 13 | 342 | 412 | 01 | 通过 |
| 表 3-8.2 | Cyclic，有 ACK | 4 | 03 | 342 | 412 | 01 | 通过 |
| 表 3-8.3 | COS，抑制 ACK | 4 | 10 | 342 | FFFF | 0F | 通过 |
| 表 3-8.3 | Cyclic，抑制 ACK | 4 | 00 | 342 | FFFF | 0F | 通过 |
| 图 3-13.1 | 事件伴随端，有 ACK | 2 | 83 | 3C2 | 415 | 01 | 通过 |
| 图 3-13.2 | 事件伴随端，抑制 ACK | 2 | 80 | FFFF | 415 | F1 | 通过 |

## 属性、服务与状态转换

实现见 [Connection 路由](../../crates/devicenet-device/src/builtin_objects/connection.rs)、[显式属性编解码](../../crates/devicenet-core/src/objects.rs)和[端点状态机](../../crates/devicenet-device/src/predefined/endpoint.rs)。路径和持久化用例见[设备单元测试](../../crates/devicenet-device/src/tests.rs)。

| 条款与场景 | 核对结果 | 测试或静态证据 | 结论 |
|---|---|---|---|
| Vol. 3 表 3-8.1、Vol. 1 表 3-4.10 | 实例 1–5 固定用途，动态显式使用 6。实例 0 的最大实例号和实例数量按实际存在的实例统计 | `Connection::instance_stats`、`deleting_individual_poll_strobe_and_multicast_instances_preserves_the_others` | 通过 |
| 属性 1、2、3，Vol. 3 表 3-8.10 | 状态和类型只读。可配置的服务端触发器在配置期接受 82 或 83，已建立和超时状态拒绝修改。实例 4 的客户端角色及 Class 0 伴随端由分配选择确定 | `server_trigger_and_fixed_produced_size_follow_configuring_access_rules`、`poll_and_event_allocation_order_matches_figures_3_13_1_and_3_13_2` | 通过 |
| 属性 4、5、6，Vol. 3 §§3-2、3-12.3 | 实例 5 接收标识符可设为 Group 2 消息 1。未指定有效标识符时写 EPR 失败，错误码 `09/05`。建立后可换组 | `multicast_requires_a_group_two_message_one_identifier_before_establishment` | 通过 |
| 属性 7、8，Vol. 1 §§3-4.5.7–8 | 固定装配由映射决定长度。配置期属性 7 接受匹配的长度，其他长度需通过有效装配路径调整。Bit-Strobe 命令为 8 字节，响应最多 8 字节 | `predefined_defaults_match_each_connection_table`、`server_trigger_and_fixed_produced_size_follow_configuring_access_rules` | 通过 |
| 属性 9，Vol. 1 §3-4.5.9、表 3-4.26 | 毫秒分辨率，成功回显 UINT。已建立时立即更新看门狗，超时状态写入保持超时。Cyclic 要求非零，COS 可关闭心跳 | `set_epr_on_timed_out_connection_skips_validate_assemblies_for_start`、`cyclic_rejects_zero_epr_while_cos_allows_zero_epr` | 通过 |
| 属性 10、11、18–22，Vol. 1 表 3-4.10 | DeviceNet 不使用属性 10、11。未启用可选超时乘数、连接绑定及并发连接，读取返回 `14` | `predefined_defaults_match_each_connection_table` | 通过 |
| 属性 12，Vol. 1 表 3-4.19、3-4.28 | I/O 接受动作 0、1、2，显式连接接受 1、3。非法值或错误载荷保留旧值 | `wta_configuring_guard_pit_le_epr_and_service_first_on_missing_attr`、`rejected_writes_preserve_the_established_connection` | 通过 |
| 属性 13–16，Vol. 1 §§3-4.5.13–16 | 路径长度按字节，使用 Packed EPATH。支持配置的字典可在 Poll 配置期改变装配路径，事件伴随端不接受 Poll 重映射 | `poll_paths_accept_assembly_connection_points_and_return_packed_paths`、`set_poll_connection_path_rejected_when_instance2_owned_by_event_companion` | 通过 |
| 属性 17，Vol. 1 §3-4.5.17 | PIT 按毫秒写入并回显。应用属性时若 EPR 非零且小于 PIT，返回 `09/11` 并保持原速率 | `invalid_epr_rolls_back_and_companion_survives_producer_auto_delete` | 通过 |
| Vol. 3 表 3-8.8、3-8.9 | Delete 和 UCMM Close 可按实例释放。其他已建立实例保留，实例不存在时拒绝 | [命令测试](../../crates/devicenet-device/tests/predefined_commands.rs)的 `ucmm_close_or_connected_delete_can_address_a_predefined_io_instance` | 通过 |
| Vol. 1 表 3-4.20、Vol. 3 表 3-8.8、3-8.9 | Connection 实例的显式 Reset 和 Apply_Attributes 为可选服务。当前对存在实例返回 `08`，预定义 I/O 支持配置期 EPR 所隐含的应用过程 | `wta_configuring_guard_pit_le_epr_and_service_first_on_missing_attr` | 可选未启用 |
| Vol. 3 图 3-13.1、3-13.2 | 先 Poll 后事件或同次申请时，实例 2 保持 Poll。先事件后申请 Poll 返回 `02/04`。无 Poll 且无输出需求可省略伴随实例 | `poll_and_event_allocation_order_matches_figures_3_13_1_and_3_13_2`、`ack_suppress_reallocation_clears_timed_out_companion` | 通过 |
| Vol. 3 §§3-13.2–5 | 应答型实例 4 的接收路径指向 ACK Handler 实例 1。抑制后接收长度为 0、路径为空。支持单独设置两个 ACK 方向的映像 | `configured_ack_images_use_separate_directions_and_survive_release`、[事件测试](../../crates/devicenet-device/tests/cos_cyclic.rs)的 `ack_payloads_route_in_both_directions_and_commit_only_on_complete_reassembly` | 通过 |

## 定时器与通知

Vol. 1 §§3-4.6.2、3-4.8.1、3-4.8.3 及表 3-4.23、3-4.25 的核对见 [Device::on_time](../../crates/devicenet-device/src/device.rs)、[端口计时](../../crates/devicenet-device/src/transport.rs)和[看门狗回归](../../crates/devicenet-device/tests/connection_watchdogs.rs)。

| 场景 | 核对结果 | 测试 | 结论 |
|---|---|---|---|
| 首次消费与续期 | 首次等待取 10 秒与 4 倍 EPR 的较大值，续期为 4 倍 EPR。EPR 为 0 不启动。Class 0 纯生产端不等待 ACK | `poll_allocation_establishment_timeout_and_reallocation`、`zero_epr_disables_watchdog_and_new_allocation_restores_defaults`、`suppressed_producer_keeps_its_established_state_without_consumer_acknowledgments` | 通过 |
| 过期通知 | 定时器实际过期时先通知字典实例号及动作，再执行动作。I/O 关闭时另发关闭事件。手动释放不产生超时 | `explicit_timeout_notifies_once_and_manual_release_is_silent`、`dynamic_timeout_notifies_once_even_when_transport_is_reaped` | 已修复 |
| TimedOut、AutoDelete、AutoReset | 动作 0 和 1 先通知后关闭映射。动作 2 保持连接并重新计时。重复提交相同时间戳不会重复超时，超出时钟可表示上限时不再排入虚假到期事件 | `io_watchdog_notifies_before_close_and_auto_reset_rearms_without_closing` | 已修复 |
| DeferredDelete | 有已建立的子连接时转为延迟删除。有效显式流量可唤醒，跨端口设置 EPR 不唤醒。最后一个子连接退出时清理父端且不重复通知 | `deferred_explicit_reopens_on_activity_and_expires_with_last_child`、`deferred_parent_reports_expiry_once_and_not_again_on_child_deletion` | 已修复 |
| 多实例同时到期 | 分别通知实例 1–5，然后通知应用失去的 I/O 绑定。测试同时覆盖 COS 和 Cyclic，未规定同刻各实例回调间的先后 | `simultaneous_watchdogs_report_each_instance_before_io_closes` | 已修复 |
| 分片接收 | 按实际消费校验长度，完整消费才重置 I/O 看门狗。旧主站的未完成分片在重新分配时失效 | [Poll 测试](../../crates/devicenet-device/tests/fragmented_poll.rs)的 `complete_consumption_refreshes_the_watchdog_even_when_input_is_unavailable`、`reallocation_discards_a_previous_owners_partial_output` | 通过 |
| 真机超时与仲裁 | 需在实际时钟分辨率、总线负载和中断延迟下复核超时、仲裁及硬件发送完成时间 | 本表仅使用显式推进的单调时钟和内存 CAN 帧 | 待实机 |

在仓库根目录运行以下命令可复查主要用例。全字节遍历覆盖的是表中列出的两类起始状态，其他状态由定向用例覆盖。

```powershell
cargo test -p devicenet-device --all-features --locked --lib --test connection_watchdogs --test group2 --test ucmm_connection --test predefined_commands --test fragmented_poll --test cos_cyclic
```
