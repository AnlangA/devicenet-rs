# 半导体对象逐项核对

依据本地 CIP Vol. 1 Ed. 3.37 §§5A-35 至 5A-39、§6-29、§6-39 和附录 C、D。以下为 MFC、EMFC 控制器的对象服务。编号为十进制，服务码和类号采用十六进制。表中“通过”指软件用例已运行，“修复”指本轮修改后已复测，“静态”指对照了代码路径，“产品”指实际支持及物理行为由应用决定。每行描述一个属性或具备同样校验规则的一组属性，不把可选项计为设备必备项。

实现入口为 [类登记与通用访问](../../crates/cip-semiconductor-objects/src/standard/mod.rs)、[应用属性校验](../../crates/cip-semiconductor-objects/src/standard/wire.rs)、[数据格式和持久化](../../crates/cip-semiconductor-objects/src/numeric.rs)、[类型及编码](../../crates/cip-semiconductor-objects/src/standard/types.rs)。可运行下列命令复测。

```powershell
cargo test --locked -p cip-semiconductor-objects --all-features --test wire_guard
cargo test --locked -p cip-semiconductor-objects -p devicenet-mfc -p devicenet-emfc --all-features
```

回归函数名可在上述源文件的单元测试、[协议边界](../../crates/cip-semiconductor-objects/tests/wire_guard.rs)、[对象集成](../../crates/cip-semiconductor-objects/tests/standard.rs)、[EMFC 验收](../../crates/devicenet-emfc/tests/odva_conformance_acceptance.rs)和 [EMFC 场景](../../crates/devicenet-emfc/tests/e2e_emfc_objects_scenarios)中检索。

## 五类对象共有的访问规则

| 条款与范围 | 规范要求及实现核对 | 证据 | 结论 |
|---|---|---|---|
| 表 5A-35.1 至 5A-39.1，实例 0 的 1、2、3 | Revision、最大实例号、实例数均为 UINT。Supervisor 修订号 2，其余 1。传感器按类型为 1 或 3 个。气体对象独立报告最高号和实际数量。 | `class0_attributes_across_s_series_match_cip_pcts`、`gas_class_list_and_instance_statistics_distinguish_empty_and_default_tables` | 通过 |
| 实例 0 的 4 至 7、99 | 可选类属性从应用读取。MFC、EMFC 无规定的非零类级子类，应用对未实现的属性应返回不支持。 | `read_class`、`class0_attributes_and_routed_declarations_follow_profile_rules` | 静态、产品 |
| 各实例 1、2 | 可选属性数 USINT 和属性编号列表。应用负责两者一致性，线缆层检查属性数宽度。 | `wire::validate`、`read_only_instance_attributes_do_not_reach_a_permissive_write_hook` | 静态、产品 |
| 表 4-10.5、4-10.6，属性分区 | 未分配的标准编号、97、98 和保留区不能由宽松后端公开。厂商属性区按公共字典处理。 | `reserved_and_unassigned_subclass_fields_never_reach_the_backend`、`sparse_gas_vendor_lookup_is_fallible_and_probes_once_per_request` | 修复 |
| 各表公共服务、附录 A | 实例按 0x0E、0x10 访问。类级 0x10 仅气体对象有入口，其只读属性拒绝写入。5A-36.6 表内 Set 码与附录 A 不同，实现沿用附录 A 标准单属性写服务 0x10。 | `supervisor_and_gas_class0_opcode_and_ro_guards`、`sensor_actuator_and_controller_ro_and_unsupported_attr_guards` | 通过，已注明文本差异 |
| §§5A-36.3.1、5A-37.2.2.1、5A-38.3.1，三类属性 3 | INT 为 0xC3、REAL 为 0xCA，默认 INT。Idle 且没有格式锁的条件下允许显式设置。首次标准 I/O 按装配选定格式，后续必须兼容。 | `io_open_synchronizes_and_retains_device_wide_data_type`、`untyped_io_does_not_overwrite_formats_or_lock_int_real` | 通过 |
| 同上，非易失写入 | 后端仅以未实现属性表示缺少可选钩子。真实错误不得伪装成功。首次连接切换格式失败时回滚已写槽位。 | `unavailable_data_type_storage_propagates_and_never_commits_ram_or_nv`、`busy_second_nv_slot_rolls_back_changed_values_and_skips_equal_slots` | 通过，断电保持待实机 |
| 表 6-29.11 至 13、6-39.11 至 14，三类属性 4 | ENGUNIT 两字节，Idle 可写。流量限计数或流量单位，压力限计数或压力单位，温度按附录 D。执行器与控制器另允许百分比、电压、电流。产品须提供对应要求的计数及工程单位。 | `validate_data_units`、`rs04_data_units_match_the_sensor_or_controller_and_require_idle` | 通过、产品 |
| 表 5A-36.3、37.3、38.3，状态字节 | 传感器及执行器的属性 7 仅低四位，控制器属性 10 仅低两位。覆盖全部 256 个原始值和预编码回调。 | `status_bytes_mask_unassigned_bits_for_typed_and_raw_values` | 修复 |

## 0x30 S-Device Supervisor

[对象实现](../../crates/cip-semiconductor-objects/src/standard/supervisor.rs)。实例 1。条款未另注时对应表 5A-35.2。

| 属性或服务 | 规范要求及实现核对 | 证据 | 结论 |
|---|---|---|---|
| 3、4 | 必选只读。类型随设备类型校验，SEMI 版本为 E54-0997。 | `identifies_profiles_and_encodes_manufacturer_and_detail_without_padding` | 通过 |
| 5、6、7、8 | 必选厂商、型号、软件、硬件文本，ASCII 长度上限分别为 20、20、6、6。必须由产品提供。 | `read_text`、`tier1_f09_supervisor_attrs_and_strict_services` | 通过、产品 |
| 9、10 | 可选序列号、设备配置文本，只读 ASCII 上限 30、50。 | `read_text` | 静态、产品 |
| 11、表 5A-35.3、12 | USINT，标准状态 1 至 6。优先使用状态回调，其次读取同名属性，缺少两者时保存最后一次成功迁移。读取失败不得放行输出。 | `unreadable_supervisor_never_uses_an_idle_fallback`、`command_only_profile_commits_only_successful_transitions_and_guards_outputs` | 通过 |
| 12、表 5A-35.4 | 位 7 区分基本及扩展方法。基本方法保留应用摘要并清位 3。扩展方法由两组已屏蔽的明细按公共、设备、厂商分组做逻辑或，显式和装配共用 `exception_status`。 | `expanded_status_uses_the_same_normalized_details_as_the_wire`、`tier1_f11_exception_status_and_details_coherence` | 修复 |
| 13、14、表 5A-35.5、6-29.10、6-39.10 | 扩展明细按大小字段编码，公共 2 字节，MFC 设备 1 字节、EMFC 2 字节。两者厂商段均 1 字节，EMFC 厂商字节按表置零。读数无效位仅在警告中使用。 | `alarm_and_warning_use_their_defined_detail_bits`、`extended_exception_gated_on_capability` | 修复 |
| 15、16 | 必选可写 BOOL。仅接受 0、1，产品控制报警、警告的产生与保存。 | `ct31_5_sds_02_services_self_test_diag_and_exception_detail` | 通过、产品 |
| 17、18 | 可选 DATE_AND_TIME 占 6 字节，时钟行为只读 USINT 为 0 至 2。 | `optional_attributes_validate_lengths_and_values_before_writing`、`wire::validate` | 修复，时钟待实机 |
| 19、20、21、22、23 | 两个日期、维护剩余时间均为 2 字节，只读。维护告警使能在条件满足时为可写 BOOL，运行时间为只读 UDINT。 | `wire::validate`、`read_only_instance_attributes_do_not_reach_a_permissive_write_hook` | 静态、产品 |
| 24、25、99 | Endpoint 是只读 BOOL，Recipe 为可写 UINT。未采用发电机子类。 | `supervisor_endpoint_is_read_only_and_recipe_is_writable` | 通过 |
| 0x05、0x06、0x07、0x4B、0x4C | Reset、Start、可选 Stop、Abort 和 Recover 按 5A-35.12 处理。重复请求用 0x0B，状态不允许用 0x0C。Critical Fault 不执行命令，当前以状态冲突报告。 | `supervisor_transitions_follow_table_5a_35_12`、`supervisor_recover_and_reset_payload_follow_vol1_table_5a_35_12` | 通过，产品执行自检 |
| 0x4E、表 5A-35.10 | TestID 0 为标准诊断，1 至 63 保留，64 至 127 在这两个设备类型未分配，128 至 255 由厂商定义。 | `perform_diagnostics_validates_id_range` | 通过、产品 |
| 表 5A-35.12 至 14 | 首个有效 I/O 触发执行，超时或删除使执行态回 Idle。超时通知与释放数值格式锁分开。身份复位、自检和故障管理依赖产品。 | `flow_controller_routes_watchdog_and_delete_without_unlocking_live_io`、`every_io_deletion_notifies_supervisor_but_only_last_unlocks_format` | 修复、产品 |

## 0x31 S-Analog Sensor

[对象实现](../../crates/cip-semiconductor-objects/src/standard/sensor.rs)。表 5A-36.2、5A-36.11。流量为实例 1，EMFC 另有压力实例 2、温度实例 3。

| 属性或服务 | 规范要求及实现核对 | 证据 | 结论 |
|---|---|---|---|
| 5、6 | Reading Valid 为只读 BOOL。Value 按当前格式提供校准后的值，缺少上游测量时报告错误。 | `sensor_value`、`enhanced_dictionary_routes_supervisor_flow_diagnostics_and_calibration` | 通过、产品 |
| 8、9 | 可选告警及警告使能 BOOL。 | `Sensor::set_attribute`、`wire::validate` | 静态、产品 |
| 10、32、33 | 满量程及上下界只读，按数据类型校验 2 或 4 字节。 | `sensor_actuator_and_controller_ro_and_unsupported_attr_guards`、`wire::validate` | 修复、产品 |
| 11、12、13、14、15、16 | Offset-A 类型由 11 选择，缺省 INT。Gain 和 Unity Gain Reference 由 13 指定，缺省 REAL。Offset-B 跟随 3。仅允许 INT、REAL。 | `wire::selector`、`wire::scalar`、`optional_attributes_validate_lengths_and_values_before_writing` | 修复、产品 |
| 17 至 24 | 报警与警告的高低限、迟滞跟随属性 3。20、24 为 UINT 毫秒。 | `optional_attributes_validate_lengths_and_values_before_writing`、`wire::validate` | 修复，动作时序待实机 |
| 25、26 | 安全状态标准枚举 0 至 4，安全值按属性 3。 | `validates_device_status_fallback_control_mode_safe_state_and_ro_fallback` | 通过、产品 |
| 27、28、29、30、31 | 自动调零使能、状态及自动量程使能为 BOOL。状态和 REAL 量程乘数只读，平均时间 UINT。 | `wire::validate`、`optional_attributes_validate_lengths_and_values_before_writing` | 修复、产品 |
| 34、36，表 5A-36.5 | 绝对变化量跟随当前类型。百分比模式改用 UINT，分辨率 0.1%，类型只允许 0、1。 | `trigger_delta_uses_percent_uint_only_when_selected` | 修复，阈值算法由产品实现 |
| 35 | 支持校准时按有效传感器关联验证。0 禁用，错误选择返回 0x09。 | `gas_calibration_list_and_sensor_attr35_cross_validation` | 通过 |
| 37 | 长度前缀符合实际内容且不超过 20 个 ASCII 字符。 | `optional_attributes_validate_lengths_and_values_before_writing` | 修复 |
| 95、96、99 | 仅流量实例公开诊断子类 1。可选累计量 ULINT、小时数 UDINT。饱和及跨复位保留由应用实现。 | `reserved_and_unassigned_subclass_fields_never_reach_the_backend`、`optional_attributes_validate_lengths_and_values_before_writing` | 修复、产品 |
| 0x4B、0x4C，表 5A-36.7 至 9 | Zero_Adjust 允许省略目标，Gain_Adjust 必须给出目标。按当前 INT 或 REAL 解码，拒绝属性路径，避免触发错误的校准。 | `service_paths_cannot_target_an_attribute`、`sensor_zero_and_gain_adjust_validate_payloads_and_data_type` | 修复，实物校准待实机 |

## 0x32 S-Analog Actuator 与 0x33 S-Single Stage Controller

[执行器](../../crates/cip-semiconductor-objects/src/standard/actuator.rs)和[控制器](../../crates/cip-semiconductor-objects/src/standard/controller.rs)均为实例 1。属性 3、4 及状态见公共表。

| 对象与属性 | 规范要求及实现核对 | 证据 | 结论 |
|---|---|---|---|
| 0x32，5、6 | Override 标准值 0 至 4，Value 跟随格式。输出由 Supervisor 状态保护。 | `actuator_override_and_value_return_object_state_conflict_outside_idle_executing` | 通过 |
| 0x32，8、9、10、11 | BOOL 使能，偏移与偏置宽度由属性 3 决定。 | `wire::validate`、`optional_attributes_validate_lengths_and_values_before_writing` | 修复、产品 |
| 0x32，12、13、14 | Gain Data Type、Unity Gain Reference 只读，增益缺省 REAL，非 REAL 时需实现 12、14。 | `wire::selector`、`read_only_instance_attributes_do_not_reach_a_permissive_write_hook` | 静态、产品 |
| 0x32，15 至 20、21、22、99 | 报警与警告高低限、迟滞、安全值跟随属性 3。安全状态 0 至 3，不采用额外子类。 | `wire::validate`、`sensor_actuator_and_controller_ro_and_unsupported_attr_guards` | 修复、产品 |
| 0x33，5、6 | 控制模式 0 至 4，设定值 INT 或有限 REAL，写入前检查设备状态。 | `validates_device_status_fallback_control_mode_safe_state_and_ro_fallback`、`supervisor_state_blocks_output_writes_when_faulted_or_aborted` | 通过 |
| 0x33，7、8、9 | 表 6-29.13、6-39.14 限制网络访问。MFC 不提供过程变量，EMFC 提供只读过程变量，均不公开 8 和 9。 | `controller_process_variable_respects_data_type_and_profile` | 通过 |
| 0x33，11、12、13、14、15、16 | 使能为 BOOL，稳定时间为 UINT，误差带按属性 3 编码。 | `optional_attributes_validate_lengths_and_values_before_writing`、`wire::validate` | 修复、产品 |
| 0x33，17、18、19、99 | 安全状态 0 至 3，安全值按属性 3。斜坡时间为 4 字节 UDINT，未使用其他子类。 | `wire::validate`、`optional_attributes_validate_lengths_and_values_before_writing` | 修复、产品 |

## 0x34 S-Gas Calibration

[对象实现](../../crates/cip-semiconductor-objects/src/standard/gas_cal.rs)。表 5A-39.1 至 5A-39.6、6-29.1、6-39.1。MFC 可选，完整 EMFC 需至少一项。

| 属性或服务 | 规范要求及实现核对 | 证据 | 结论 |
|---|---|---|---|
| 0x4B 类服务、实例 3、4 | 请求无属性和数据。列表头 UINT，每条为实例号、气体号、有效传感器号三个 UINT。拒绝重复实例、实例 0 与越界传感器号，传感器号 0 合法但不可激活。支持稀疏编号。 | `gas_ids_and_sensor_associations_are_checked_before_publication`、`gas_class_list_and_instance_statistics_distinguish_empty_and_default_tables`、`service_paths_cannot_target_an_attribute` | 修复 |
| 5 | Gas Symbol 采用 SHORT_STRING，线缆按 §C-2.1.2 单字节编码。内部保留 UTF-8 表示，最多 64 个内部字节。 | `gas_symbols_round_trip_latin1_and_keep_utf8_in_the_application` | 修复，测试全部 256 个字符 |
| 6、7 | 满量程按 REAL 加 ENGUNIT 编码为 6 字节，附加倍率为 4 字节 REAL，拒绝非有限值。 | `rs03_rs04_gas_full_scale_units_defaults_class0_set_and_subclass` | 通过 |
| 8、9、10 | 校准日期 DATE、校准气体号 UINT、修正系数 REAL，存在时只读。 | `write_gas_slot_attribute_distinguishes_absent_optional_ro_from_present_ro` | 通过、产品 |
| 95、96、99 | 可选标准温压子类可提供校准压力与温度，两个 REAL 均只读。子类声明须与实际产品一致。 | `actuator_and_controller_data_units_set_require_idle_and_gas_cal_subclass_unimplemented` | 通过、产品 |

## 验证边界

- 这些表覆盖当前 MFC、EMFC 的 S 系列对象接口。其他设备类型的发电机、真空计、PID 等专用子类不在两个控制器的实施范围。
- 只验证软件能控制的路径、访问、编码、状态门控和回调结果。报警判定、工程单位换算、物理输出的安全状态与校准过程需要产品实现及台架验证。
- 扩展摘要读取时会查询报警和警告明细。应用应确保在同一采样周期返回一致的快照。气体实例列表由动态回调枚举，产品仍需保证表稳定、实例号唯一、适用传感器有效。
