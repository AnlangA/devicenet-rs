# MFC 与 EMFC 设备模型、装配及生命周期核对

核对范围为 CIP Vol. 1 Ed. 3.37 §§6-29、6-39（PDF 第 1121–1131、1213–1224 页）中适用于流量控制器的要求。字节偏移从 Assembly 的 Data 属性起算，长度不含 CAN 与分片头。方向以设备为准，输入由设备生产，输出由设备消费。

“通过”表示有对应软件回归，“已修复”表示本轮改动后复测通过。“可选未实现”表示当前不声明相应实例。“待产品验证”表示必须由具体固件、应用回调或物理设备提供证据。所有端到端用例均使用软件 CAN 帧。

## 对象与接口

入口为 [MFC](../../crates/devicenet-mfc/src/lib.rs)、[EMFC](../../crates/devicenet-emfc/src/lib.rs)、[公共 Profile](../../crates/cip-semiconductor-objects/src/profile.rs) 和 [FlowController](../../crates/cip-semiconductor-objects/src/controller.rs)。下表按默认控制器能力核对。库允许手工裁剪能力，缺少必选项的配置不能宣称符合完整控制器模型。MFM 和 EMFM 流量计不属于这两个专用入口。

| 条款 | 核对结果 | 代码或回归函数 | 结论 |
|---|---|---|---|
| §§6-29、6-39.1、表 6-29.1、6-39.1 | 专用构造器和原位构造器固定 Identity 属性 2，MFC 为 `0x1A`，EMFC 为 `0x27`，其余制造信息保留 | 两个包的 `profile_constructors_pin_identity_and_retain_factory_poll_after_remapping` | 已修复 |
| 表 6-29.1、6-39.1，基础对象 | 设备提供 Identity、Message Router、DeviceNet、Connection；启用 Poll 的网络配置支持显式和 I/O 连接。Local 只做本地对象访问 | `reset_kind_type0_vs_type1_and_mfc_device_integration`、`emfc_device_group2_poll_and_identity_reset_types` | 通过 |
| 表 6-29.1、6-39.1，流控对象 | 主管、阀门执行器、单级控制器各 1 个。MFC 传感器 1 为流量，EMFC 还要求传感器 2 为上游压力、3 为上游温度 | `tier1_f09_cprofiletest_full_class_scan_0x01_to_0xff`、`three_sensor_instances_and_gas_calibration_0x4b` | 通过 |
| 表 6-29.1、6-39.1，气体校准 | MFC 可选，EMFC 至少 1 个。运行时实例枚举来自产品，出厂配置、实际气体表与 EDS 需一致 | `tier1_f09_gas_calibration_get_all_instances_and_attrs`、`enhanced_dictionary_routes_supervisor_flow_diagnostics_and_calibration` | 路由通过，气体表待产品验证 |
| §§6-29.1.1–2、6-39.3–4 | 不声明类级子类。流量传感器实例 1 的属性 99 为 1。气体标准温压子类可选，未实现该属性返回 `0x14` | `tier1_f09_analog_sensor_three_instances_cal_and_attr35`、`rs03_rs04_gas_full_scale_units_defaults_class0_set_and_subclass` | 通过 |
| §§6-29.2–3、6-29.8、6-39.5–6、6-39.10 | Message Router 访问 S 系列对象和 Assembly。I/O 与显式访问共享装配映射。主管命令操作应用状态，Identity 复位处理整机状态 | `tier1_f09_supervisor_attrs_and_strict_services`、`tier1_f08_identity_attrs_gaa_and_reset_0_1_2_after_tx_confirm` | 通过 |
| §§6-29.7、6-39.9 | 类型、工程单位、流量控制器属性的访问限制由各 S 对象处理。表 6-29.13 禁止网络访问过程变量，表 6-39.14 允许 EMFC 只读 | `rs04_data_units_match_the_sensor_or_controller_and_require_idle`、`tier1_f09_single_stage_controller_setpoint_and_no_attr8_9` | 通过，产品支持的具体单位待核 |
| §§6-29.2、6-39.5，实际调节 | 产品负责原子采样、流量修正、阀门驱动、控制算法和安全输出。协议栈传递完整命令，不能核实真实流量、校准精度或机械动作 | [应用接口](../../crates/cip-semiconductor-objects/src/lib.rs) 中的 `SemiconductorDevice` | 待产品验证 |

## 装配编号逐项核对

表 6-29.6–8、6-39.6–8 的要求由 [AssemblyLayout 与编解码器](../../crates/cip-semiconductor-objects/src/assembly.rs) 及 [Assembly 后端](../../crates/cip-semiconductor-objects/src/profile/assembly.rs) 实现。所有实例号为十进制。状态与 Override 各占 1 字节，INT 为有符号 16 位，REAL 为 32 位，数值均按低字节在前编码。

- `standard_instance_ranges_follow_each_controller_profile` 独立列出两种控制器的必选实例、长度、类型与方向，逐一核对 1–25 的可解析性。可选未实现项只验证未注册。
- `mfc_assemblies_2_6_7_8_14_18_19_20_encode_decode_and_gate_capabilities`、`all_ten_emfc_assemblies_encode_and_decode_wire_layouts` 验证下表已实现项的 Data 属性读写。
- [REAL 端到端用例](../../crates/devicenet-emfc/tests/real_profile.rs) 的 `all_required_assemblies_have_the_specified_sizes_and_real_byte_layouts` 验证实际长度和浮点字节。启用 `host-codec` 时另有 `int_host_codecs_round_trip_and_validate`、`real_host_codecs_round_trip_and_validate`。

| 实例 | 方向 | MFC | EMFC | 现有实现的字节偏移与长度，或可选用途 |
|---:|---|---|---|---|
| 1 | 输入 | 可选未实现 | 可选未实现 | INT 流量 |
| 2 | 输入 | 默认通过 | 默认通过 | 3 字节，状态 0，流量 1–2 |
| 3 | 输入 | 可选未实现 | 可选未实现 | INT 流量和阀位，带状态 |
| 4 | 输入 | 可选未实现 | 可选未实现 | INT 流量和设定值，带状态 |
| 5 | 输入 | 可选未实现 | 可选未实现 | INT 流量、设定值和阀位，带状态 |
| 6 | 输入 | 通过 | 通过 | 8 字节，状态 0，流量 1–2，设定值 3–4，Override 5，阀位 6–7 |
| 7 | 输出 | 默认通过 | 默认通过 | 2 字节，设定值 0–1 |
| 8 | 输出 | 通过 | 通过 | 3 字节，Override 0，设定值 1–2 |
| 9 | 输入 | 可选未实现 | 可选未实现 | 仅状态 |
| 10 | 输入 | 可选未实现 | 不使用 | 状态与报警明细 |
| 11 | 输入 | 可选未实现 | 不使用 | 状态与警告明细 |
| 12 | 输入 | 可选未实现 | 不使用 | 状态与两类明细 |
| 13 | 输入 | 可选未实现 | 可选未实现 | REAL 流量 |
| 14 | 输入 | 通过 | 通过 | 5 字节，状态 0，流量 1–4 |
| 15 | 输入 | 可选未实现 | 可选未实现 | REAL 流量和阀位，带状态 |
| 16 | 输入 | 可选未实现 | 可选未实现 | REAL 流量和设定值，带状态 |
| 17 | 输入 | 可选未实现 | 可选未实现 | REAL 流量、设定值和阀位，带状态 |
| 18 | 输入 | 通过 | 通过 | 14 字节，状态 0，流量 1–4，设定值 5–8，Override 9，阀位 10–13 |
| 19 | 输出 | 通过 | 通过 | 4 字节，设定值 0–3 |
| 20 | 输出 | 通过 | 通过 | 5 字节，Override 0，设定值 1–4 |
| 21 | 输入 | 不适用 | 通过 | 7 字节，状态 0，流量 1–2，压力 3–4，温度 5–6 |
| 22 | 输入 | 不适用 | 可选未实现 | INT 流量、阀位、压力和温度，带状态 |
| 23 | 输入 | 不适用 | 通过 | 13 字节，状态 0，流量 1–4，压力 5–8，温度 9–12 |
| 24 | 输入 | 不适用 | 可选未实现 | REAL 流量、阀位、压力和温度，带状态 |
| 25 | 输入 | 不适用 | 可选未实现 | EMFC 状态与两类明细 |

## 映射、异常位与生命周期

| 条款与场景 | 实现和边界 | 可复测用例 | 结论 |
|---|---|---|---|
| 表 6-29.6、6-39.6，默认装配 | 专用入口在支持 Poll 的网络模式下先绑定 2/7。选择 18/20 后 Type 0 保留当前映射，Type 1 恢复 2/7。直接使用通用 `Device::new` 的应用自行配置 | `profile_constructors_pin_identity_and_retain_factory_poll_after_remapping` | 已修复 |
| 表 6-29.8、6-39.8，成员来源 | 流量、压力、温度分别对应 `0x31/1..3/6`，设定值对应 `0x33/1/6`，Override 和阀位对应 `0x32/1/5、6`。上游缺测返回 `0x02` | `assembly_six_encodes_one_sample_in_little_endian_field_order`、`enhanced_input_uses_one_sample_and_the_same_upstream_channels_as_explicit`、`missing_upstream_channels_never_appear_as_valid_zero_measurements` | 通过 |
| 表 5A-5.3–5，装配对象 | 类修订号 3。静态 Data 属性 3 按固定长度读写，Size 属性 4 返回字节数。错误长度和无效 Override 在输出回调前拒绝 | `assembly_class0_and_size_attributes_reflect_capabilities`、`invalid_lengths_and_reserved_modes_are_rejected_before_callback` | 通过 |
| §§6-29.6、6-39.8.1，类型互斥 | 第一个有效标准绑定锁定类型，不允许在同一对或并行标准连接混合 INT 与 REAL。最后一个标准绑定关闭才解除类型锁 | `standard_binding_rejects_mixed_int_and_real_and_leaves_empty_untyped`、`wire_establishment_and_release_control_the_device_wide_format` | 通过 |
| 同上，NV 失败 | 先读所有回滚值，后续槽位失败时补偿已完成的写操作。读失败、补偿失败均有专门测试。实际掉电原子性由存储后端保证 | `busy_second_nv_slot_rolls_back_changed_values_and_skips_equal_slots`、`on_io_open_rolls_back_prior_nv_slots_on_mid_loop_failure` | 软件通过，掉电待实机 |
| 表 5A-35.4，状态 0x30/1/12 | 基本模式保留合法摘要位。扩展模式对报警和警告的公共、设备、厂商三段分别汇总，位 3 清零。所有输入装配的首字节与显式读取使用同一规则 | `expanded_detail_controls_the_summary_of_every_standard_input`、`tier1_f11_exception_status_and_details_coherence` | 已修复 |
| 表 5A-35.5、6-29.10、6-39.10，明细 | 公共两字节掩码为 `5F 7D`。设备首字节低六位依次对应流量读数无效、低、高、控制异常、阀位低、高。EMFC 第二字节低六位依次对应压力低、高、温度低、高、压力无效、温度无效。读数无效只进入警告。MFC 厂商字节由产品定义，EMFC 厂商字节清零 | [主管对象](../../crates/cip-semiconductor-objects/src/standard/supervisor.rs) 的 `alarm_and_warning_use_their_defined_detail_bits`、`expanded_status_uses_the_same_normalized_details_as_the_wire` | 已修复 |
| §3-4.6.2、表 5A-35.12，看门狗 | 显式超时只转发给产品。I/O 的 AutoReset 使 Executing 回到 Idle，连接仍持有原格式锁。其余 I/O 超时动作通过关闭通知回到 Idle | `flow_controller_routes_watchdog_and_delete_without_unlocking_live_io` | 已修复 |
| 表 5A-35.12，删除 | 每次有效 I/O 关闭均通知主管。仍有其他标准连接时，主管状态与数值锁分开处理 | `every_io_deletion_notifies_supervisor_but_only_last_unlocks_format`、`rs04_each_io_deletion_notifies_supervisor_and_both_profiles_include_real` | 已修复 |
| Vol. 3 §2-9，快照 | 保持同一报文的分片与重传数据一致。启用扩展异常时，产品需为一次读取提供与该过程样本一致的报警及警告明细 | `tier1_f07_single_snapshot_atomicity_across_multi_fragment_poll`、`a_lost_ack_retransmits_the_original_emfc_sample` | 软件通过，采样同步待产品验证 |

复测命令

```powershell
cargo test --locked --all-features -p cip-semiconductor-objects -p devicenet-mfc -p devicenet-emfc
```
