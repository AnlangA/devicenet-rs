# 主站、扫描器、组播与 Group 2 代理

本页核对 `devicenet-host`。未注明卷号的章节出自 DeviceNet Vol. 3 Ed. 1.16，CIP 条款出自 Vol. 1 Ed. 3.37。“通过”和“已修复”均指主机内存帧、软件时钟或 Rust 主从站联测结果。测试名称中的 real device 表示项目内的从站状态机。硬件 CAN 过滤器、实际仲裁延时、驱动丢帧和断电恢复仍需在台架验证。

## 地址、发现与显式连接

实现见 [主站状态机](../../crates/devicenet-host/src/scanner/engine.rs)、[单节点准入](../../crates/devicenet-host/src/admission.rs)、[会话](../../crates/devicenet-host/src/session.rs)、[本地服务器](../../crates/devicenet-host/src/local.rs)。测试位于 [主站测试目录](../../crates/devicenet-host/tests)及相应实现模块。

| 条款与场景 | 规范要点及实现核对 | 测试函数或代码入口 | 结论 |
|---|---|---|---|
| §§2-2、3-16.1，六位 MAC | 0 和 63 都可寻址，不能添加本机。移除完成前不复用槽。跨两轮稀疏地址核对查询结果 | `sparse_peers_and_staged_channels_follow_registration_across_slot_reuse`、`zero_capacity_has_no_addressable_slot` | 通过 |
| §2-3，重复 MAC | 探测帧实际发出后才开始等待。重复地址故障撤回当前发送，旧令牌失效 | `admission_has_priority_and_withdraws_stale_mailboxes_on_fault` | 通过 |
| §2-3、CIP §5A-2.3，准入身份 | 非法厂商号、序列号不得发起新准入。可用 `try_start_network` 观察错误，原邮箱与网络身份保持不变 | `invalid_admission_fields_do_not_replace_a_live_mailbox` | 已修复 |
| CIP §§5A-2.3、C-2.1.2，产品字段 | 单独配置网络身份时可读厂商号和序列号。未提供产品信息时读取相应字段或整组返回 `0x02`。配置完整身份后名称按最多 32 个 Latin-1 字节编码 | `partial_network_identity_never_fabricates_product_data` | 已修复 |
| CIP §5A-2.4.1，复位 | 本地主站支持实例 1 的 Type 0，成功回复确认发出后才触发复位。手动模式通知应用，托管模式重新探测 | `identity_reset_rechecks_the_local_mac_only_after_its_response_wins_arbitration`、`manual_mode_local_identity_reset_notifies_application_via_take_reset` | 通过 |
| §5-4.2.3–4，总线关闭 | 仅计入有效网络状态下的故障。重复故障通知不能重复增加计数 | `bus_off_ignores_offline_manual_and_already_faulted_managed_states` | 通过 |
| 表 2-7.5 注 2，Node Ping | 使用组选择 F，匹配响应 CAN ID、目的地址、XID、`94 20 01` 及长度。晚到响应不能抢占驱动持有的重试帧 | `matches_only_the_targeted_ucmm_node_ping_response`、`late_response_does_not_replace_a_retry_in_the_driver_mailbox` | 通过 |
| §§2-7.1.1、2-7.2.1–2，动态连接 | Group 1/3 使用源地址和源消息 ID。Group 2 的两个消息 ID 须由服务器返回且彼此不同。响应先匹配 CAN ID、MAC、XID，再解码 | `group_one_and_two_open_use_distinct_identifiers_and_reply_before_reset`、`negotiated_server_source_id_and_body_format_drive_connected_routing` | 通过 |
| §§2-7.2.2、2-7.2.4–5，关闭 | 保存小端 UINT 实例号，后续格式校验失败时仍可关闭。迟到的成功 Open 也需回收 | `unusable_open_is_closed_before_the_scanner_retries`、`closes_the_instance_from_a_late_open_response` | 通过 |
| §2-7.2.7、表 2-7.8，组选择失败 | 识别 `02/01`，切换可用消息组。已知 UCMM 节点不能因候选组无响应被误判为 Group 2 Only | `known_ucmm_target_is_never_allocated_as_group2_only_when_an_alternate_open_times_out` | 通过 |
| §§2-7.3、2-9.3，短格式 | 支持 8/8、8/16、16/16、16/8。16/16 的 UINT 配置请求超出单帧载荷时要分片 | `negotiated_message_format_sets_the_class_and_instance_widths`、`wide_configuration_fragments_on_both_dynamic_and_predefined_connections` | 通过 |
| §2-7.3.2，格式 4 | 本项目客户端只支持四种短格式。服务器返回无法使用的路径格式时，保留连接实例以便关闭 | `UcmmSession::accept_open` | 受限 |
| §2-9.3.1、表 2-9.6，本地末片确认 | 以前收到末片就执行写服务。现在先等待末片 ACK 的发送完成，重试期间状态不变，超时废弃待执行请求 | `local_set_commits_only_when_final_fragment_ack_is_sent`、`watchdog_expiry_clears_abandoned_fragmented_reset_latch` | 已修复 |
| §§2-10.1–2，等待与恢复 | 在实际发送后计时。保留短缓冲未读结果，链路重建不重复交付已完成请求。分片超时选项见[分片核查](fragmentation.md) | `explicit_response_deadline_starts_after_a_successful_transmission`、`scanner_preserved_response_survives_buffer_too_small_and_reopen` | 通过 |

## 预定义连接与 I/O

对应 [I/O 调度](../../crates/devicenet-host/src/io/scanner.rs)、[按 MAC 与消息 ID 路由](../../crates/devicenet-host/src/io/routes.rs)、[主站配置流程](../../crates/devicenet-host/src/scanner/peer.rs)。按节点与报文类型查找在固定大小的索引上完成。共享组成员更新、计时器和发送调度还需访问多个槽。

| 条款与场景 | 规范要点及实现核对 | 测试函数或代码入口 | 结论 |
|---|---|---|---|
| §§3-5.1–2、3-15.1，分配 | 检查显式、Poll、COS、Cyclic、确认抑制组合。Allocate 成功回复包含格式字节，截断或超长不能继续建立 I/O | `allocation_rejects_conflicting_choices_and_only_enables_allocated_poll`、`invalid_allocate_and_release_success_lengths_never_advance_to_configuration` | 通过 |
| §§3-5.2、3-5.5，错误处理 | 其他控制器已占用时不触发释放。同一分配者收到已分配的 `0B/02` 时执行释放与重分配 | `allocation_denied_for_another_owner_cannot_trigger_a_release`、`group2_reconcile_0b_02_immediately_reallocates_after_release` | 通过 |
| §§3-5.3–4，释放 | Release Choice 不带确认抑制位。移除请求须等待连接释放及在途控制帧结束后才能回收扫描槽 | `release_with_ack_suppress_strips_reserved_bit`、`remove_immediately_reclaims_peer_slot_and_clears_deadline_after_release` | 通过 |
| §3-5.2、CIP §§3-4.5.9、3-4.5.17，实际计时 | EPR 和 PIT 检查服务器返回的实际值。非零输入看门狗须大于实际事件周期，否则阻止上线 | `rounded_epr_respects_the_application_watchdog_before_attaching_io`、`configuration_checks_timer_responses_and_the_multicast_set_ack` | 通过 |
| §3-10，Bit-Strobe | 多个成员共享一个 8 字节命令，各自只使用其 MAC 对应的位。空闲时零长度，断链清空位图 | `one_strobe_contains_both_output_bits_and_accepts_each_members_reply`、`link_loss_clears_the_shared_bit_strobe_command` | 通过 |
| §§3-11、2-9.2，Poll | 依照连接的两个方向长度分别分片，覆盖最大 255 字节测试图像。过长响应不可写入有效输入 | `poll_exchanges_255_byte_fragmented_payload_with_group2_client`、`oversized_unfragmented_poll_input_returns_too_large` | 通过 |
| §3-12.3，初始组播 | 先设置连接 5 的属性 5，再设置 EPR。组地址须为控制器或实际成员地址，暂存成员等待锚点上线，其他成员依赖锚点时禁止直接移除 | `multicast_non_anchor_attaches_automatically_when_anchor_comes_online`、`multicast_anchor_conflicts_leave_staged_references_intact` | 通过 |
| §3-12.3，锚点丢失 | 以前其他节点可持续使用旧组地址。现在最多保留驱动持有的一个旧帧，停止后续分片。托管扫描器选择最低的可用成员地址，在线修改各成员的 `0x05/5/5`，等待确认后恢复 | `losing_a_multicast_anchor_stops_stale_commands_even_mid_fragment`、`multicast_rebinds_two_group2_members_and_uses_the_lowest_live_mac` | 已修复 |
| §3-12.3，重新生产 | 真实 Rust 从站联测中，MAC 12 失联后，MAC 14 保持在线，读回的消费 ID 为 `0x471`。本项目交接时清空旧输出，首次发送 Idle，重新写入后才发送新命令 | `scanner_multicast_non_anchor_joins_anchor_with_two_real_devices` | 已修复 |
| §§3-13.1–6，事件连接 | 单向事件可与 Poll 共存，双向事件不能和 Poll 重用同一命令口。确认数据和普通图像分别处理，零长度确认有效 | `input_only_cos_can_share_a_peer_with_poll_but_cannot_duplicate_the_output_port`、`optional_ack_paths_have_independent_fragment_buffers` | 通过 |
| CIP §5A-31.6.3，ACK 与重试 | 计时器区分新数据、心跳和重试。抑制期间重试既不延长 PIT 也不推迟心跳 | `cos_retry_during_inhibit_does_not_extend_inhibit_or_heartbeat`、`unacknowledged_cos_heartbeat_does_not_block_new_data` | 通过 |
| §§3-7、3-16.1，地址过滤 | 63 个远端同时配置 252 个通道，按 Group 1 消息号 12 至 15 区分收帧。事件 ACK 和 Poll 响应只交给当前拥有者 | `every_remote_can_route_all_four_group_one_responses`、`poll_identifier_changes_from_ack_to_data_only_after_successful_detach` | 通过 |

## Group 2 Only 准入与工具代理

见 [工具代理](../../crates/devicenet-host/src/proxy/mod.rs)、[虚拟连接](../../crates/devicenet-host/src/proxy/tool.rs)、[代理回归测试](../../crates/devicenet-host/tests/proxy.rs)。

| 条款与场景 | 规范要点及实现核对 | 测试函数或代码入口 | 结论 |
|---|---|---|---|
| §§3-14、3-15.1，普通模式 | 两次 UCMM Open 分别等待至少一秒，均无响应才可进入 Group 2 Only 分配。分配也允许一次超时重试 | `two_open_timeouts_count_only_confirmed_transmissions`、`allocation_retries_once_and_never_allows_poll_on_silence` | 通过 |
| §3-15.1，快速连接 | 未实现可选 QuickConnect 并发探测。独立 Group2Client 的预认证入口要求调用者完成准入 | `Group2Admission::new`、`Group2Client::allocate_prequalified` | 受限 |
| §3-15.2，代理 Open | 仅接受 Group 3，服务器源号固定为 4，连接实例为 1，沿用下游协商格式。错误请求及重复来源得到错误响应 | `tools_see_the_owned_server_and_distinct_virtual_connections` | 通过 |
| §3-15.2，虚拟连接 | 对直接寻址的 Connection 实例 1 在工具侧本地处理，不把该会话的 EPR、关闭等操作交给从站 | `malformed_and_oversized_local_requests_remain_local`、`proxy_forwards_fragmented_request_without_request_copy_buffer_and_enforces_cooldown` | 通过 |
| §3-15.3，双向转发 | 转换请求与响应的 CAN ID、MAC，保留事务位。多个工具共用下游显式端口并轮流发送 | `per_tool_queue_shares_one_explicit_port_with_the_controller`、`actual_ucmm_tool_reads_identity_on_actual_group2_only_server` | 通过 |
| §§2-9.3、3-15.3，分片双跳 | 上游请求和下游响应分别在末片 ACK 发出后交付。未完成确认时不能执行本地修改、抢先转发、重复提交 | `retrying_final_ack_does_not_dispatch_or_forward_a_request`、`reassembles_fragments_and_keeps_both_hops_acknowledged` | 已修复 |
| §2-7.3.4，错误应答 | `0x94` 优先按错误响应解析。即使原服务为 `0x14`，缺失状态字段或通用状态为零也不得当作成功返回 | `malformed_error_reply_cannot_become_a_success_response` | 已修复 |
| §3-15.4.1，代理失联 | 下游等待超时后隔离不确定端口。旧响应不得投递到新会话 | `timeout_cannot_deliver_an_old_reply_to_a_new_tool` | 通过 |
| §3-15.4.2，竞争分配 | 发现阶段监听其他客户端的 Open，对同一目标的低 MAC 竞争者退让。运行期检测到相同 UCMM 响应源时退出代理 | `competing_controller_with_lower_mac_prevents_group2_allocation`、`duplicate_proxy_retires_peer_without_discarding_fragmented_app_result` | 通过 |

独立 `IoScanner` 仅调度已建立的 I/O，不管理远端显式会话。失去锚点后会禁止继续使用失效 ID，调用方负责重配组播成员。托管 `Scanner` 内置上述重选流程。独立 `Group2Client` 负责一条显式连接和 Poll，控制器还需提供工具代理。应使用托管主站或协调 `Group2Proxy` 的端口所有权。代理检查的是直接请求目标，不能独立重写复合厂商服务中的内部路径。
