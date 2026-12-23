# CAN 标识符、网络准入与 UCMM 动态显式连接

核对范围为 DeviceNet Vol. 3 Ed. 1.16 §§2-2 至 2-7、§§3-2 至 3-4，以及 CIP Vol. 1 Ed. 3.37 中相关的连接、身份与单属性服务条款。下表中未注明卷号的条款来自 Vol. 3。软件实测使用内存 CAN 帧和独立的毫秒时钟，不能证明物理层时序、仪表接线或 ODVA 认证结果。

## 本轮复现与修正

| 输入或边界 | 修复前 | 修复后 |
| --- | --- | --- |
| 未分配的保留厂商号或序列号 0 作为本机身份 | 构造后进入 Checking 并排队发出重复地址探测 | 启动时保持 AwaitingIdentity。已有合法身份时拒绝无效更新，原状态、帧和令牌不变。`try_set_identity` 返回 `0x09` |
| 动态连接的 CAN ID 和 MAC 均匹配，但 DLC 只有 1 | 单独调用 `connected_route` 会得到有效路由 | 对三个消息组及 Frag、XID 的全部组合均不匹配。上层收帧入口原先另有长度检查 |
| 在 `u64::MAX - 9999` 刷新 10 秒看门狗 | 9999 ms 后提前超时 | 超过时钟范围时无可触发的截止时间，恰好到达上限的截止时间仍有效 |
| EPR 为 1 ms，在时钟上限前 3 ms 关闭 Group 2 连接 | 尚未等待 4 ms 即可重新分配 | 满 4 ms 才能复用。零 EPR 可立即复用。极限时刻测试用于验证边界运算 |

## CAN 与网络准入

实现和同文件单元测试见 [can.rs](../../crates/devicenet-core/src/can.rs)、[can_id.rs](../../crates/devicenet-core/src/protocol/can_id.rs) 与 [network.rs](../../crates/devicenet-core/src/network.rs)。网络恢复集成测试见 [persistence.rs](../../crates/devicenet-device/tests/persistence.rs)。

| 条款 | 场景和预期 | 实现与证据 | 结论 |
| --- | --- | --- | --- |
| §2-2、图 2-2.1 | MAC 0–63，标准 CAN ID 为 11 位，经典帧数据最多 8 字节 | `MacId::new`、`CanFrame::from_raw`，`address_can_id_baud_rate_and_frame_boundaries` | 软件实测 |
| §2-2.1 | 0x000–0x3FF 由 4 位消息号与源 MAC 组成 | `group1_id`、`parse_group1`，`can_id_codecs_round_trip_entire_11bit_space` 穷举 2048 个标识符 | 软件实测 |
| §2-2.2 | 0x400–0x5FF 的 MAC 位于位 8–3，消息号 6、7 留给预定义管理和重复检测 | `group2_id`、`Group2Message`，`predefined_group_messages_and_ucmm_ids_match_wire_constants` | 软件实测 |
| §2-2.3 | 0x600–0x7BF，动态源 ID 0–4，5 为管理响应，6 为管理请求 | `group3_id`、`parse_ucmm_request`、`parse_ucmm_response`，`explicit_group_conversions_and_identifiers` | 软件实测 |
| §2-2.4、§2-11 | 0x7C0–0x7EF 为第 4 组，0x7F0–0x7FF 在 DeviceNet 中无效 | 通用 CAN 帧可承载全部 11 位 ID，`is_invalid_devicenet_id` 单独判定。组 1–4 解码均拒绝无效段 | 范围已实测，未实现可选离线连接集 |
| 表 2-3.1 | 首次发送未确认时不启用等待定时器，重试保留令牌 | `complete_tx_at`、`both_checks_wait_one_second_from_successful_transmission` | 软件实测 |
| §§2-3.1–2 | 两次发送成功后各等待至少 1000 ms。晚到的时钟更新不会跳过第二次等待 | `on_time`、`next_deadline`，`nonzero_boot_ms_enforces_full_one_second_waits_even_before_on_time`、`clock_exhaustion_never_shortens_duplicate_detection` | 软件实测 |
| §§2-3.1–2 | 发送或等待期间收到同址请求或响应进入通信故障。异址不影响状态 | `receive_duplicate`、`conflicting_peer_prevents_online_transition`、`remote_physical_port_does_not_filter_conflicts_or_leak_into_defense` | 软件实测 |
| §§2-3.1–2 | 在线同址请求触发防御帧，同址响应导致通信故障，在途防御帧不得被改写 | `online_node_defends_its_address_using_its_own_identity`、`duplicate_mac_probe_while_defense_pending_returns_receive_busy` | 软件实测 |
| §2-3.3、图 2-3.2、表 2-3.3 | 7 字节帧，首字节含方向和 7 位物理端口，后续为小端厂商号及序列号 | `duplicate_check_routes_every_mac_port_and_direction_by_id_and_length` 检查 64 个 MAC、256 个首字节值及 0–8 的 DLC。收到同址帧时不按对方身份过滤冲突 | 软件实测 |
| §2-3.3.1、Vol. 1 表 5A-2.4、§5A-2.3.1.6 | 本机不得使用保留厂商号或零序列号 | `Identity::validate_network`、`invalid_network_identity_never_queues_a_duplicate_check`。厂商是否获得分配、序列号是否唯一须由生产端确认 | 已修复并实测 |
| §2-3.3.1 | 单个物理接口的本地端口号取 0，多物理接口应能区分 | `NetworkAccess::duplicate_frame` 固定发端口 0，能解析对端 0–127 | 只支持本地单接口 |
| 表 2-3.1、§5-4.2.3 | 检查中 Bus-Off 转故障，在线依据 BOI 决定保持或重新准入 | `NetworkAccess::bus_off`、`Device::bus_off`，`recovered_port_rechecks_address_and_second_bus_off_holds_in_reset` | 软件实测，CAN 控制器真实复位待实机 |
| 表 2-3.1 注 1 | 发送未成功或错误被动时不得提前推进，驱动负责过滤本机回送 | `TxOutcome::Retry`、`tx_token_bumps_on_reset_bus_off_and_completion`。单节点缺少总线 ACK 时的控制器行为需台架验证 | 待实机 |
| §2-3.4 | QuickConnect 仅适用于启用该功能的设备 | `NetworkAccess` 使用普通双探测流程 | 不适用，未声明支持 |

## 显式报文与未连接消息管理

核心实现见 [message_group.rs](../../crates/devicenet-core/src/message_group.rs) 和 [ucmm.rs](../../crates/devicenet-core/src/ucmm.rs)。回归入口为 [ucmm_responder.rs](../../crates/devicenet-core/tests/ucmm_responder.rs)、[ucmm_connection.rs](../../crates/devicenet-device/tests/ucmm_connection.rs)、[ucmm_formats.rs](../../crates/devicenet-device/tests/ucmm_formats.rs)。

| 条款 | 场景和预期 | 实现与证据 | 结论 |
| --- | --- | --- | --- |
| §§2-4.1、2-5、2-6 | 按角色区分 UCMM 管理、已连接显式访问和预定义连接，显式连接为点对点 | `UcmmResponder`、`open_negotiates_body_format_and_routes_only_its_peer_and_identifier`、`dynamic_wide_fragments_and_predefined_narrow_frames_reach_distinct_registers` | 软件实测 |
| §§2-4.2、3-4 | 动态 I/O 可通过 Connection 类 Create 和 Apply_Attributes 建立 | 当前支持 UCMM 动态显式和预定义 I/O，没有实现通用的动态 I/O 创建 | 不适用，未声明支持 |
| 表 2-7.1、2-7.2 | 头后必须有服务或分片控制字节。组 1/3 的请求头携带目标 MAC，组 2 的请求头携带源 MAC。响应回显 XID | `connected_route`、`a_header_without_a_service_or_fragment_control_is_not_a_connected_message`、`negotiated_identifiers_match_connection_attributes_and_connected_routes` | 已修复并实测 |
| §2-7.1.2、表 2-7.3 | 请求服务高位必须为 0，回复服务高位置 1 | `decode_request_parts`、`decode_request_rejects_reply_services_and_encode_rejects_unexpected_attributes` | 软件实测 |
| 图 2-7.7、表 2-7.4–6 | Open 参数的保留高半字节由接收端忽略。依请求选择短格式。组 2 忽略请求的源 ID，组 3 仅接受 0–4 | `open_matrix_checks_all_group_source_and_format_nibbles` 穷举 65,536 种参数组合，2,960 种成功。失败不写成功响应、不分配连接 | 软件实测 |
| 表 2-7.5 注 2 | 组选择 F 的 Node Ping 返回 20/01，已有连接与看门狗不变 | `node_ping_returns_20_01_without_mutating_an_existing_connection`、`node_ping_filters_port_and_destination_and_echoes_xid_to_the_can_source` | 软件实测 |
| §§2-7.2.2–3、图 2-7.8、表 2-7.7 | 响应给出实际格式、源和目的消息号、UINT 实例编号。组 2 使用双向 ID 对 | `MessageIds::open_reply`、`negotiated_identifiers_match_connection_attributes_and_connected_routes` | 软件实测 |
| §§2-7.2.4–6 | Close 使用两字节实例号。有效时释放并返回空成功载荷，无效实例返回 16/FF | `management`、`open_negotiates_body_format_and_routes_only_its_peer_and_identifier`、`ucmm_rejects_invalid_parameters_and_distinguishes_duplicate_from_full` | 软件实测 |
| 表 2-7.8 | 非管理服务 08/FF，不支持的消息组 02/01，保留组 20/01，无槽 02/02，无可用 ID 02/03，非法源 20/02，组 1/3 重复打开 02/04 | `ucmm_rejects_invalid_parameters_and_distinguishes_duplicate_from_full`、`scanner_reserves_producer_four_and_protects_it_during_the_watchdog_reuse_delay`、`group2_open_conflict_returns_no_more_connections_or_identifiers_never_duplicate_open` | 软件实测 |
| §2-7.3.1、Vol. 1 §§A-4.12–13 | 短格式 0–3 按协商宽度编解码类和实例，小端多字节，单属性 ID 始终占 1 字节 | `short_message_format_sets_each_id_width`、`short_requests_reject_truncated_paths_and_overwide_ids_without_partial_writes`、`all_short_formats_route_single_and_multiframe_reads_without_address_aliasing` | 软件实测 |
| §2-7.3.2、表 2-7.4 | 格式 4 为 Packed EPATH，请求方可提出，响应方可返回自己支持的短格式 | `ucmm_body_formats_newtype_enforces_non_empty_valid_bitset`、`reserved_body_formats_rejected_with_invalid_parameter_while_cip_path_falls_back` | 仅协商 0–3，未启用格式 4 传输 |
| §§2-7.3.3–4 | 成功响应携带回复服务码，失败使用 94、通用码和附加码，无附加信息用 FF | `ucmm_rejects_invalid_parameters_and_distinguishes_duplicate_from_full`、`group_three_fragmented_response_uses_the_negotiated_ports_and_peer_header` | 软件实测 |

## 连接对象实例 6

| 条款 | 场景和预期 | 实现与证据 | 结论 |
| --- | --- | --- | --- |
| §§3-2.1–4、表 3-2.1–4 | 属性 3 不附加序列计数。属性 4、5 为协商 CAN ID。属性 6 的组 1、2、3 取值为 00、21、33 | `negotiated_identifiers_match_connection_attributes_and_connected_routes` 对三组分别读回 1–9、12–17 的实际字节 | 软件实测 |
| Vol. 1 §§3-4.5.7–9、3-4.5.13–17 | 属性 7、8 反映容量，EPR 默认 2500 ms，显式路径和禁止时间为空或 0。写入后回显实际 EPR，输出不足不得提交 | `read_explicit_connection_attr`、`verifies_public_inputs_before_allocating_or_committing_an_object_write` | 软件实测 |
| Vol. 1 表 3-4.19、3-4.25、3-4.28 | 看门狗默认自动删除。延迟删除在子连接存续时保留，最后一个子连接结束后关闭，经其他端口改参数不得唤醒 | `writes_from_another_port_do_not_wake_or_delete_a_deferred_connection`、`ucmm_deferred_delete_closes_when_child_io_watchdog_expires` | 软件实测 |
| Vol. 1 §§3-4.5.9、3-4.6.2 | 非零 EPR 按四倍间隔看门，零值关闭定时。过期通知仅适用于待处理的定时器 | `expired_action_observes_only_unprocessed_watchdog_events`、`watchdog_never_expires_before_a_full_interval_at_clock_exhaustion` | 已修复并实测 |
| Vol. 1 §A-4.9 | Delete 只能指向连接实例，属性路径不允许删除整个连接 | `delete_with_an_attribute_never_deletes_the_dynamic_instance` | 软件实测 |
| §3-3 | 重新分配前隔离所释放的消息号。不同组分别计时，不提前复用 | `group_cooldowns_are_tracked_independently_across_groups_1_2_and_3`、`dynamic_ids_wait_the_full_reuse_delay_even_at_clock_exhaustion` | 已修复并实测 |
| §§2-7.2、3-3 | 动态资源受实现配置限制。资源用尽应返回相应错误 | 当前设备仅有一个动态显式实例，组 1/3 分别提供五个可轮换的生产 ID，组 2 使用一对。主站本地响应端仅提供组 3 的 ID 4 | 静态核对，资源耗尽行为已实测 |

## 复测

```powershell
cargo test --locked --all-features -p devicenet-core
cargo test --locked --all-features -p devicenet-device --test ucmm_connection --test ucmm_formats --test persistence
```
