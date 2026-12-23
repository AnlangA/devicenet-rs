# 从站预定义 I/O 与确认处理

核对范围为 DeviceNet Vol. 3 Ed. 1.16 §§3-10 至 3-13，以及 CIP Vol. 1 Ed. 3.37 §§3-4、5A-31 和表 5A-35.12。下表中的“通过”表示用模拟 CAN 帧、对象字典和单调时钟回归通过。“已修复”表示先复现了偏差，再用同一场景验证改动。“静态核对”与“受限”列出未直接执行或未提供的功能。

## 接收路径、有效长度与状态

实现见 [预定义连接收发](../../crates/devicenet-device/src/predefined/mod.rs)、[Poll 收发状态机](../../crates/devicenet-device/src/poll.rs)和 [Bit-Strobe 处理](../../crates/devicenet-device/src/predefined_commands.rs)。回归入口为 [预定义命令](../../crates/devicenet-device/tests/predefined_commands.rs)、[分片 Poll](../../crates/devicenet-device/tests/fragmented_poll.rs)及[连接属性](../../crates/devicenet-device/src/predefined/tests.rs)。

| 条款与场景 | 规范要点及实现核对 | 测试函数或代码入口 | 结论 |
|---|---|---|---|
| Vol. 3 §3-10.1、图 3-10.2，位序 | 每个地址对应一个位。逐一测试地址 0 至 63，发送仅本位置位的位串及其反码，检查低字节低位和高字节高位 | `strobe_maps_each_address_to_its_own_little_endian_bit` | 通过 |
| §3-10.1，接收条件 | 仅接收所属控制器的命令，未分配、配置中、其他控制器及非 0/8 字节的帧不能写输出。忙时重试不会重复写入 | `strobe_consumes_only_its_bit_and_retries_without_repeating_a_write` | 通过 |
| §3-10.1，Idle、Run 及纯触发 | 0 字节保持旧输出，8 字节为 Run。仅输入设备允许忽略输出位，响应上限 8 字节 | `strobe_can_trigger_a_sample_without_consuming_the_bit`、`strobe_consumes_only_its_bit_and_retries_without_repeating_a_write` | 通过 |
| §3-10.2、Vol. 1 §3-4.5.7，短响应 | 最大长度为 8 时，字典成功返回 3 字节就发这 3 字节。零长度、越界报告或读取失败返回无有效数据 | `strobe_returns_only_the_valid_sample_prefix` | 已修复 |
| §3-10.3，传输类 | 从站实例 3 的 Class 2 在交付命令前采样，Class 3 交付后采样。配置期校验允许的传输类别 | `strobe_response`、`server_trigger_and_fixed_produced_size_follow_configuring_access_rules` | 静态核对，Class 2 数据时序另由 Poll 验证 |
| §3-11.1，Poll 触发 | Group 2 消息 5 以设备地址寻址。无输出映射时允许零字节触发，保持 Idle 并采样输入 | `zero_output_poll_treats_zero_byte_frame_as_idle_while_sampling_inputs` | 通过 |
| §3-11.1、表 2-9.3，分片消费 | 按消费上限接收。缺分片头、序号错、超长或连接已释放均不能拼出有效输出。短帧不覆盖固定布局输出 | `idle_and_short_polls_follow_the_negotiated_image_length`、`reallocation_discards_a_previous_owners_partial_output` | 通过 |
| §3-11.2、Vol. 1 §3-4.5.7，实际长度 | 产生尺寸为上限。配置 8 字节时短数据直接发，配置 9 字节时即使只发 3 字节也带单片头。超出缓冲区的返回长度按无数据处理 | `poll_uses_the_actual_length_but_fragments_by_connection_size` | 已修复 |
| §3-11.2，无有效数据 | 字典拒绝 Class 3 输出或无法取得输入时回无数据。分片连接仍发 `0x3F`，下次正常命令独立处理 | `poll_dispatch_errors_follow_vol3_empty_reply_and_keep_fragmentation_clean` | 通过 |
| §3-11.3、Vol. 1 §§3-4.5.3.2–3，采样顺序 | Class 2 使用命令前的快照，Class 3 使用命令交付后的快照。覆盖分片重叠、非对称缓冲及 255 字节双向数据 | `fragmented_commands_and_frozen_responses_survive_all_buffer_boundaries`、`class_two_freezes_the_input_even_if_the_application_rejects_the_command` | 通过 |
| Vol. 1 §§3-4.5.8、3-4.6.2，看门狗 | 完整、未越界的命令刷新看门狗，即使应用读取失败。半包不刷新，超长消息丢弃且不应答 | `complete_consumption_refreshes_the_watchdog_even_when_input_is_unavailable`、`poll_dispatch_errors_follow_vol3_empty_reply_and_keep_fragmentation_clean` | 通过 |
| Vol. 3 §§3-12.1、3-12.3，组播地址 | 实例 5 属性 5 初值 `0xFFFF`，需先设置 Group 2 消息 1 的连接 ID。未设时写 EPR 返回 `0x09/0x05`。可在线换组，仅接收新组命令 | `multicast_checks_its_assigned_group_and_holds_output_on_idle`、`multicast_requires_a_group_two_message_one_identifier_before_establishment` | 通过 |
| §3-12.2，组播应答 | Group 1 消息 12 使用设备自身 MAC。9 字节连接成功产生 2 字节时返回 `0x3F` 和这两个字节 | `multicast_short_response_keeps_the_fragment_header` | 已修复 |
| §3-12.3，组播分片 | 更新消费 ID 时撤销未完成的旧组命令。发送多帧响应时固定应用快照，允许零字节 Idle | `multicast_freezes_one_sample_and_reassembles_only_within_the_same_group` | 通过 |
| §§3-10.4、3-11.4、3-12.4、3-13.7 | 这些示例给出设备组合与接线场景。软件测试覆盖其消息机制，未按图搭建实物网络 | 上述各模式测试 | 待实机 |

## COS、Cyclic 和 Acknowledge Handler

实现和单元测试见 [COS/Cyclic 生产器](../../crates/devicenet-device/src/cos_cyclic.rs)、[0x2B 服务路由](../../crates/devicenet-device/src/builtin_objects/ack_handler.rs)。联测见 [COS/Cyclic 连接](../../crates/devicenet-device/tests/cos_cyclic.rs)、[基础类路由](../../crates/devicenet-device/tests/class_routing.rs)及[设备状态机](../../crates/devicenet-device/src/tests.rs)。

| 条款与场景 | 规范要点及实现核对 | 测试函数或代码入口 | 结论 |
|---|---|---|---|
| Vol. 3 §3-13、图 3-13.1–2，分配方向 | 实例 2 接收控制器数据，实例 4 产生从站数据。先 Poll 再分配事件可共用实例 2，反向顺序返回 `0x02/0x04` | `poll_before_cos_keeps_instance_two_and_reverse_order_is_rejected`、`poll_and_event_allocation_order_matches_figures_3_13_1_and_3_13_2` | 通过 |
| §§3-13.1、3-13.6，确认抑制 | 同时分配 Poll 和抑制确认的 COS 时，Poll 仍应答。单独抑制确认的事件通道使用 Class 0，不等待确认 | `acknowledged_poll_remains_independent_of_ack_suppressed_cos`、`suppressed_producer_keeps_its_established_state_without_consumer_acknowledgments` | 通过 |
| §§3-13.2–3，控制器输出与设备确认 | Group 2 消息 5 的完整输出只交付一次。默认由 Group 1 消息 15 发零长度确认，非空确认允许分片 | `acknowledged_cos_uses_independent_input_output_and_ack_ids`、`ack_payloads_route_in_both_directions_and_commit_only_on_complete_reassembly` | 通过 |
| §3-13.4，设备生产 | Group 1 消息 13 发送事件或周期数据。无有效读数时仍遵守连接的分片规则，首次生产与后续心跳分别冻结快照 | `cyclic_suppressed_fragments_one_snapshot_and_signals_invalid_data`、`unacknowledged_cyclic_reassembles_output_and_repeats_a_frozen_input_on_schedule` | 通过 |
| §3-13.5、Vol. 1 §5A-31.6.1，控制器确认 | Group 2 消息 2 地址匹配且整包在上限内才确认。可携带独立输出，只有完整匹配长度的非空数据写入固定装配 | `ack_payloads_route_in_both_directions_and_commit_only_on_complete_reassembly` | 通过 |
| Vol. 1 表 5A-35.12，Supervisor 状态 | 本机发送完成与重发不等同于收到有效应用数据。实例 2 实际交付控制器输出或实例 4 交付带数据确认时才通知 Supervisor。空确认不通知 | `only_consumed_data_notifies_the_supervisor` | 已修复 |
| §§5A-31.1–2，类属性与服务 | 编译并启用相应网络模式时，静态实例 1 对外可见。支持类属性 1–3 的读取。不提供可选的动态创建和批量删除 | `every_advertised_class_protects_standard_metadata_and_accepts_extensions`、`AckHandler::enabled` | 通过，静态模型 |
| 表 5A-31.3，实例属性 1 | 确认定时器为 1–65535 ms 的 UINT，默认 16 ms，设置回显实际值。拒绝零、缺字节和多字节，回包空间不足时不提交写入 | `ack_handler_rejects_bad_lengths_and_reports_full_timer_range`、`ack_handler_validates_writes` | 通过 |
| 表 5A-31.3，属性 2 | 重试上限为 USINT，默认 1。覆盖 0、1、255，成功设置后重置当前计数 | `ack_handler_rejects_bad_lengths_and_reports_full_timer_range`、`device_resets_restore_the_inactive_ack_handler_defaults` | 通过 |
| 表 5A-31.3，属性 3 | 非活动时可写预定义生产实例 4，活动时只读。抑制确认的生产连接不激活确认处理器 | `ack_handler_validates_writes` | 通过 |
| 表 5A-31.3，属性 4–5 | 未公开可选的 ACK 成员列表及容量，读写返回 `0x14` | `ack_handler_rejects_bad_lengths_and_reports_full_timer_range` | 受限，未选配 |
| 表 5A-31.3，属性 6–7 | 一个可配置的带数据确认路径。未配置时列表为空。路径含实例号、字长和 Padded EPATH。拒绝网络写入 | `ack_handler_validates_writes`、`ack_handler_rejects_bad_lengths_and_reports_full_timer_range` | 通过 |
| §§5A-31.4–5，实例服务 | 支持 Get/Set 单属性。可选的实例 Delete、Add/Remove AckData Path 未实现，应用在分配前通过配置 API 选路 | `AckHandler::instance_service`、`PredefinedSet::configure_ack` | 静态核对，受限 |
| §§5A-31.6.1–2，确认路径 | 确认模式下实例 4 的消费路径指向 0x2B/1。一个预定义控制器对应一条确认路径。未实现通用多消费者示例 | `configured_ack_images_use_separate_directions_and_survive_release`、`invalid_ack_image_preserves_previous_configuration_and_empty_ack_is_the_default` | 通过，限预定义点对点 |
| §5A-31.6.3，确认等待、PIT 和重发 | 等待 ACK 或禁止发送期间积累最新变化。确认超时时若仍处于 PIT 则重发冻结映像。重发不会重启原 PIT 和 EPR | `cos_with_pit_delivers_latest_data_and_retries_the_frozen_image`、`lost_ack_retries_once_and_ack_before_tx_completion_prevents_a_retry` | 通过 |
| §§3-4.5.17、3-4.6.3，在线修改 PIT | 当前禁止时间保持不变，下一次生产才采用新值。关闭周期采样后仍会在 PIT 到期时处理已排队的数据 | `changing_pit_preserves_the_running_timer_and_applies_to_the_next_production`、`cos_next_deadline_wakes_at_inhibit_until_when_sample_period_is_zero` | 通过 |
| §3-4.6.1，心跳与采样 | 关闭自动采样后仍支持脏通知和 EPR 心跳。EPR 为零时不设心跳期限，Cyclic 拒绝零周期 | `cos_sample_period_zero_resamples_live_input_on_epr_heartbeat`、`cyclic_rejects_zero_epr_while_cos_allows_zero_epr` | 通过 |
| §§3-4.6、5A-31.6.3，时钟边界 | 精确落在最后一个可表示毫秒的心跳只发送一次。超出时钟范围的 ACK、PIT 和采样期限不能提前触发，真实 ACK 仍可解除等待 | `reachable_final_tick_does_not_trigger_an_endless_heartbeat`、`incomplete_ack_and_inhibit_intervals_still_block_new_data_at_clock_limit` | 已修复 |
| 表 5A-31.6–7，删除和超时 | 释放、删除、超时撤销生产状态，保留确认处理器属性及已锁存事件。整机复位才恢复默认值 | `closing_a_producer_preserves_the_handler_until_device_reset`、`auto_delete_stops_instance_4_and_preserves_ack_handler`、`device_resets_restore_the_inactive_ack_handler_defaults` | 通过 |

## 解释边界与复测

- Vol. 3 §3-13.2 的无数据示例写为 `0x0F`，与表 2-9.2、2-9.3 及 §3-11.1 不一致。这里按收发状态表使用 `0x3F`，并在[分片核对](fragmentation.md)中区分显式消息的另一套规则。建议使用分析仪复核目标控制器发送的空闲帧。
- Vol. 1 §§3-4.5.17、3-4.6.3 的通用规则不因传输触发计时器到期重启 PIT。已确认生产按更具体的 §5A-31.6.3 处理，心跳启动 PIT，纯重试只启动 ACK 计时器。
- 传输层允许成功返回的短输入。静态 Assembly 的固定长度由对象层校验。固定输出收到未达到映射长度的数据时不会部分更新。控制器丢失组播锚点后的恢复属于主站职责。
- 从站测试覆盖报文内容和事件顺序，未测真实 CAN 驱动的中断延迟、仲裁抖动、物理总线负载或 CT 台架。

```powershell
cargo test --locked --all-features -p devicenet-device --lib --test class_routing --test cos_cyclic --test fragmented_poll --test predefined_commands
```
