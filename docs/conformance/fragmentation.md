# DeviceNet 分片、重组与显式超时核对

按 DeviceNet Vol. 3 Ed. 1.16 §§2-8 至 2-10（PDF 第 60 至 78 页）和 CIP Vol. 1 Ed. 3.37 §3-4 对照。表中“通过”表示相应软件用例通过，使用内存中的 CAN 帧和显式推进的时钟。“已修复”表示本轮调整实现并复测通过。应用配置、物理时序、硬件驱动另列边界。

## 分片触发与 I/O

实现入口为 [协议位定义](../../crates/devicenet-core/src/protocol/fragment.rs)、[I/O 分片器](../../crates/devicenet-core/src/io_fragment.rs)、[设备 Poll](../../crates/devicenet-device/src/poll.rs)、[主站 I/O 发送](../../crates/devicenet-host/src/io/scanner.rs)与[主站 I/O 接收](../../crates/devicenet-host/src/io/channel.rs)。

回归代码见 [I/O 分片测试](../../crates/devicenet-core/tests/io_fragments.rs)、[Poll 测试](../../crates/devicenet-device/tests/fragmented_poll.rs)和[主站多通道测试](../../crates/devicenet-host/tests/io.rs)。

| 条款与场景 | 实现核对 | 可复测用例 | 结论 |
|---|---|---|---|
| §2-8、§2-9.2 图 2-9.5，连接尺寸 ≤ 8 | 直接传输应用数据，长度为 0 时不加分片头 | `zero_output_poll_treats_zero_byte_frame_as_idle_while_sampling_inputs` | 通过 |
| §2-9、Vol. 1 §§3-4.5.7–8，连接尺寸 8 与 9 | 发送和接收分别按本方向的连接尺寸决定是否启用分片，短样本只发送实际长度 | `poll_uses_the_actual_length_but_fragments_by_connection_size` | 通过 |
| §2-9.1 图 2-9.1–2，§2-9.2 图 2-9.4 | I/O 控制字节位于偏移 0，高两位为类型，低六位为计数。15 字节拆成 7、7、1 字节 | `fifteen_bytes_and_the_single_fragment_marker` | 通过 |
| 表 2-9.1、2-9.2，仅一片的 I/O | 对已启用分片的连接，0 至 7 字节数据加 `0x3F`。空帧缺少控制字节 | `single_fragment_accepts_zero_to_seven_bytes_while_empty_multi_fragments_fail` | 通过 |
| §2-9.1 计数回卷 | 经过 63 后回到 0，保留中片或尾片类型，继续同一条消息 | `the_six_bit_fragment_count_wraps_without_restarting_the_message` | 通过 |
| 表 2-9.3 首片与新序列 | 等待首片与已有部分数据两种状态下遍历全部 256 个控制字节，验证新首片替换、单片立即交付、错误后丢弃残片 | `every_io_control_byte_follows_the_initial_and_receiving_state_matrices` | 通过 |
| 表 2-9.3 中片、末片、错误 ACK | 缺少首片、计数跳变、超出缓冲区或意外 ACK 时清除半包，不交付残缺输出 | `wrong_sequence_overflow_and_unexpected_ack_discard_the_partial_image` | 通过 |
| §2-9.2、Vol. 1 §§3-4.5.7–8 尺寸边界 | 分片游标与累计长度受 UINT 上限约束。上层按协商长度裁切接收空间，超限数据不向应用交付 | `connection_size_limit_is_enforced_even_with_extra_receive_storage`、`group2_admission_proof_and_oversized_poll_rejection_with_real_device` | 通过 |
| §2-9.2 连续传输 | 片间等待驱动完成，不发送逐片协议 ACK。共享输出冻结，接收方独立重组 | `multicast_freezes_one_shared_fragmented_output_and_reassembles_per_member`、`poll_exchanges_255_byte_fragmented_payload_with_group2_client` | 通过 |
| Vol. 1 表 3-4.23 脚注 3，接收看门狗 | 设备在完整消费后刷新 I/O 看门狗。重新分配丢弃前任的半包 | `complete_consumption_refreshes_the_watchdog_even_when_input_is_unavailable`、`reallocation_discards_a_previous_owners_partial_output` | 通过 |

## 显式分片与 ACK

实现和单元测试见 [ExplicitFragmentEngine](../../crates/devicenet-core/src/explicit_fragment.rs)及 [ExplicitExchange](../../crates/devicenet-host/src/explicit.rs)。跨端口处理见 [设备显式接收](../../crates/devicenet-device/src/explicit.rs)、[双端口测试](../../crates/devicenet-device/tests/interleaved_explicit.rs)、[主站分片测试](../../crates/devicenet-host/tests/scanner_explicit.rs)。

| 条款与场景 | 实现核对 | 可复测用例 | 结论 |
|---|---|---|---|
| §2-9、图 2-9.3，显式消息 | 按每次实际长度决定是否分片。含服务码的正文最多 7 字节可单帧发送，分片时每帧最多携带 6 字节正文 | `scanner_reassembles_long_responses_and_fragmented_requests_over_both_transports` | 通过 |
| §2-7.1.1、§2-9.3.1，头部一致性 | 请求与应答的 XID 必须一致，即使两者 MAC 字段含义不同。错误的路由组合在进入发送队列前返回 `InvalidRequest` | `inconsistent_xids_cannot_start_an_exchange` | 已修复 |
| 图 2-7.14、§2-10.2，错误应答 | `0x94` 有固定的错误码与附加码。截断或超长的错误体不能作为服务 `0x14` 的成功结果。带分片标志的伪错误首片不能取消末片 ACK 定时器 | `a_truncated_error_response_never_decodes_as_service_success`、`fragmented_error_does_not_cancel_the_request_final_ack_timer` | 已修复 |
| 图 2-9.8、表 2-9.4，ACK 格式 | 三字节 ACK 携带分片标志、原 XID、计数及状态。成功为 0，容量不足为 1 | `capacity_seven_rejects_first_fragment_immediately_with_too_much_data` | 通过 |
| 表 2-9.5 发送首片、中片、尾片 | 首片计数 0，只有正确 ACK 才推进游标，重发保持原字节与计数。跨 63 后中片计数回卷 | `transmitting_wraps_only_after_ack_and_retries_the_same_fragment` | 通过 |
| 表 2-9.5 等待确认 | 错误计数和错误 XID 不推进。首次超时重发一次，重发确认发送后重新计时，第二次超时终止 | `retries_once_after_wire_completion_and_ignores_stale_acks`、`aborted_fragmented_reply_clears_prior_reception` | 通过 |
| 表 2-9.4–5 非零确认状态 | 接收匹配的非零 ACK 时终止本次发送。主站区分容量不足和其他非零状态，不主动生成保留状态 | `reset_preserves_monotonic_clock_and_distinguishes_fragment_rejection_status` | 通过 |
| 表 2-9.6 新首片 | 首片替换旧半包，随后仅接受新路由的续片 | `new_first_fragment_replaces_incomplete_data_and_uses_the_new_xid` | 通过 |
| 表 2-9.6 非零首片计数 | 遍历 1 至 63，丢弃当前显式序列且不确认。标准正文与状态表对 `0x3F` 有差异，见下文 | `every_nonzero_explicit_first_count_discards_the_incomplete_series` | 采用状态表，待实机 |
| 表 2-9.6 重复末片 | 重复控制字节只重发确认，应用只消费一次。独立的预定义、UCMM 端口互不覆盖 | `fragmented_response_reads_from_engine_and_preserves_duplicate_final_ack`、`duplicate_final_is_reacknowledged_independently_per_port` | 通过 |
| 表 2-9.6 中片或末片溢出 | 退回状态 1，重发同一被拒片时重放负确认，不恢复旧半包 | `lost_negative_ack_is_replayed_without_resuming_reassembly`、`overflow_retransmission_repeats_only_the_nack` | 通过 |
| 表 2-9.6 单帧插入、Vol. 1 表 3-4.25 | 接收下一条完整消息时丢弃旧半包。错路由或错 XID 的续片不刷新该连接看门狗 | `watchdog_activity_tracks_accepted_frames_and_unfragmented_requests_cancel_partial_data`、`traffic_on_one_connection_does_not_restart_the_other_inactivity_timer` | 通过 |
| §2-9.3.1 末片交付 | 设备确认末片的 ACK 发出后执行服务，主站在最终 ACK 发出前不发布结果 | `fragmented_empty_explicit_returns_not_enough_data`、`fragmented_response_reads_from_engine_and_preserves_duplicate_final_ack` | 通过 |

## 客户端超时与同步

| 条款与场景 | 实现核对 | 可复测用例 | 结论 |
|---|---|---|---|
| §2-10.1 请求计时 | 驱动未确认发送时不开始等待应答。`Retry` 保留原帧与发送令牌 | [Group 2](../../crates/devicenet-host/tests/group2.rs) 的 `busy_driver_preserves_the_single_frame_and_defers_timeout_until_transmitted`、[UCMM](../../crates/devicenet-host/tests/ucmm.rs) 的 `explicit_response_deadline_starts_after_a_successful_transmission` | 通过 |
| §2-10.1 单次响应超时 | 独立使用 `ExplicitExchange` 时，禁用刚超时的应答路由与 XID 组合，下一次可使用相反 XID。收到有效应答后恢复同步 | `response_timeout_requires_new_xid_and_valid_response_restores_sync` | 已修复 |
| §2-10.1 图 2-10.1，连续两次响应超时 | 两个 XID 均有歧义时返回 `NotConnected`。应用应重建连接后调用 `reset`，单独清除本地状态不能清除线上的迟到报文 | `consecutive_response_timeouts_quarantine_both_xids_until_resync` | 已修复 |
| §2-10.2 图 2-10.2，末片 ACK 丢失 | 采用标准列出的应答替代方案。只有最后一片已发送后才接受匹配的成功应答或错误应答 | `first_fragment_timeouts_require_resynchronization_and_ignore_early_replies`、`fragmented_error_does_not_cancel_the_request_final_ack_timer` | 通过 |
| §2-10.2 图 2-10.3–4，首片 ACK 连续超时 | 保留原请求的完整内容。可重发同一请求、尝试非分片请求或重新建连。仅尾部不同的分片请求仍被拒绝 | `first_fragment_timeout_allows_an_identical_retry_after_rejecting_different_tail` | 通过 |

## 边界与复测

- **显式首片计数。** Vol. 3 §2-9.1 与 §2-9.3.1 正文（PDF 第 62、68 页）描述了单片值 `0x3F`。同卷第 73 页将后续事件矩阵列为正式定义，表 2-9.5、2-9.6（第 74、75 页）限定显式首片计数为零。本栈以这两张表为准，I/O 单片按表 2-9.3 接受 `0x3F`。建议在对应版次的 CT 台架上单独确认显式首片的判定。
- **调用方责任。** `IoFragmenter` 接收冻结快照，连接层负责发送前的长度校验，`IoReassembly` 接收按消费尺寸限定的切片。设备与主站均须先按 CAN ID 和 MAC 选择连接。独立的 `ExplicitExchange` 应绑定一条连接，重建时调用 `reset`。高层会话可在单次超时后提前转入恢复。
- **计时边界。** 本库默认显式 ACK 和响应等待均为 1000 ms。Vol. 3 允许应用决定等待时间。测试不覆盖实际仲裁延迟、驱动发送完成中断或硬件丢帧概率。

在仓库根目录复测以上软件路径。

```powershell
cargo test --locked --all-features -p devicenet-core -p devicenet-host
cargo test --locked --all-features -p devicenet-device --test fragmented_poll --test interleaved_explicit
```
